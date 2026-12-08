# jetty-vt 05, Input encoding: keys, paste, focus, mouse. Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** fill plan 01's `input/` stubs so `jetty-vt` turns host input (key events, paste text, focus changes, mouse
events) into the bytes the program receives, against the modes in force at the moment of the call: legacy xterm keys,
modifyOtherKeys, the kitty keyboard protocol, bracketed and sanitized paste, focus reports, and X10, UTF-8 (1005) and
SGR (1006) mouse reports.

**Architecture:**
- `input` sits beside `ops` and only reads (plan 01's layers). Each entry point takes the narrowest state it needs
  (`&Modes`, plus the active `KittyFlags` for keys) and appends to the caller's `Vec<u8>`. The encoders are pure and
  stateless: no allocation beyond `out`'s growth, no state kept between calls.
- One module per encoding: `keymap` (what each named key is, in legacy and kitty form), `legacy` (xterm keys),
  `modify_other_keys` (`CSI 27 ; m ; k ~`), `kitty` (`CSI … u`), `paste`, `mouse_report`, and `seq` (the byte
  writers they share). `input/mod.rs` holds the four contract entry points, focus, and the newline-mode pass.
- Keys go through one pipeline: kitty flags set → `kitty`; else a release → nothing; else `modify_other_keys` when it
  reports the key; else `legacy`. Then, with LNM set, every CR the call appended becomes CR LF.

**Tech Stack:** Rust 1.100, edition 2024; no new dependency. `vt-diff` corpus TOML for the conformance cases.

**Spec:** [the jetty-vt design](../specs/2026-12-07-jetty-vt-engine-design.md) §5.3 and §6 (binding),
[the inventory](../specs/2026-12-07-vt-engine-inventory.md) (rows named by their exact Key cell),
[the roadmap](2026-12-08-jetty-vt-roadmap.md) (05's row in § Ownership is this plan's scope),
[plan 01](2026-12-08-jetty-vt-01-foundation.md) (§ Interfaces for later plans: the contract this plan codes against).

## Global Constraints

- Worktree: `/home/ben-page/Solutions/jetty-vt-05` on branch `plan/vt-05`, created by the run from `plan/vt-plans`.
  Work only there. Never push, never touch `main` or another worktree; land only when the owner asks.
- Scope: the files under `crates/jetty-vt/src/input/`, the new `crates/jetty-vt/tests/input.rs`, the corpus files
  `tools/vt-diff/corpus/05-*.toml`, `known-failures.toml`, `uncovered.txt`, and one section of
  `docs/engineering/jetty-vt.md`. Editing any other module is a stop-and-report.
- Plan 01's contracts are fixed: `encode_key(modes: &Modes, kitty: KittyFlags, event: &KeyEvent, out: &mut Vec<u8>)`,
  `encode_paste(modes: &Modes, text: &str, out: &mut Vec<u8>)`, `encode_focus(modes: &Modes, focused: bool, out: &mut
  Vec<u8>)`, `encode_mouse(modes: &Modes, screen: ScreenKind, event: &MouseEvent, out: &mut Vec<u8>)`,
  `encode_text(kitty: KittyFlags, text: &str, out: &mut Vec<u8>)` in `input/mod.rs`, and the public
  types in `input/key.rs` and `input/mouse.rs`. A signature that does not fit is a stop-and-report, never an edit (see
  § Deviations).
- Pure crate (design §3.2): no I/O, clocks, threads or OS calls; `#![forbid(unsafe_code)]`; workspace lints; no new
  dependency. No `unwrap`/`expect` outside tests. Encoders allocate nothing themselves: they `reserve` and append to
  `out` (the paste encoder reserves `text.len() + 12` once).
- API surface: nothing new is `pub`. New items are private or `pub(super)` (visible to `input` and its children;
  `pub(crate)` only for the five entry points 01 fixed); `input/mod.rs` declares the new submodules privately. Rustdoc
  on every public item (the 01 types this plan documents) and on every item that is `pub(super)` or wider. One
  responsibility per module (§ Module map); a file past ~400 lines is split by responsibility.
- Idiomatic Rust (standards §2, Rust API Guidelines): enums for key classes and forms, not flag soup; newtypes over
  bare integers where a value has a unit; iterators where clearer; `#[must_use]` on functions that return whether they
  wrote; no `get_` prefixes; typed errors if any function can fail. Comments only where the code cannot say why (a ruling's source, a
  non-obvious invariant); the architecture goes in `docs/engineering/jetty-vt.md` (Task 6).
- Stub convention (01): each `input` stub carries `Body: plan 05.` in its doc and may carry
  `#[expect(<lint>, reason = "body: plan 05")]` and `_name` parameters. Filling a body removes all three.
- Every corpus expected value is a ruling (design §6.1): `sources` quote the deciding sentence from the primary source
  (fetch the page; never from memory), one source per entry; `principle` names 1-5. Never take an expected value from
  rio-vt or alacritty output. If a source contradicts a value proposed here, follow the source, change the unit test to
  match, and record the deviation in the ruling list. If two primary sources contradict each other, stop and report.
- Gate before every code commit: `scripts/check.sh 2>&1 | tee target/check.log` then
  `grep -E '^test result' target/check.log | awk '{p+=$4; f+=$6} END {print "Passed: " p ", Failed: " f}'`; report
  that line ("Passed: N, Failed: 0"). Show every new test failing once before trusting it to pass.
- Git: commits authored `Ben Page <744035+ben-page@users.noreply.github.com>` (already configured; never write git
  config); Conventional Commits scoped `jetty-vt`, `vt-diff`, or `docs(jetty-vt)`; stage by path (never `git add -A`
  or `git add .`; never `git stash`); read `git show --stat` after each commit; every message ends with a blank line
  and then `Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm`.

## Review Focus

1. **A paste of megabytes** (a log file) must take linear time and produce exactly one output byte per input byte
   except where a rule says otherwise; marker removal must not rescan. Task 1 `a_megabyte_paste_is_linear_and_exact`.
2. **Mouse coordinates at and past every encoding's limit** (column 222, 223 and 400 in the default encoding; 94, 95,
   2014, 2015 in UTF-8; `u16::MAX` in SGR) never panic, overflow or emit a malformed report. Task 2
   `default_encoding_limit_and_past_end`, `utf8_encoding_limits`, `sgr_coordinates_at_u16_max`.
3. **Ctrl on a non-Latin layout** (Cyrillic `с` with Ctrl, base layout key `c`) must still send `^C`, or Ctrl+C stops
   interrupting programs for those users. Task 3 `ctrl_on_a_non_latin_layout_uses_the_base_key`.
4. **Text that is not typeable** (a key event whose `text` holds a control, several characters, or nothing) never
   sends a control the user did not type and never sends associated text with controls. Task 3
   `text_with_controls_is_not_sent`, Task 5 `associated_text_never_holds_controls`.
5. **A mode change between two events** (DECCKM toggled, bracketed paste turned off) is honored by the very next
   encode: the engine reads its live modes on every call. Task 6 `encoders_read_the_live_modes`.
6. **Releases, modifier-only presses and keys with no legacy form** in legacy mode send nothing at all (no stray
   bytes). Task 3 `keys_without_a_legacy_form_send_nothing`, `releases_send_nothing`.

---

## Interfaces consumed (plan 01, landed before this plan runs)

```rust
// input/mod.rs (05 fills the bodies)
pub(crate) fn encode_key(modes: &Modes, kitty: KittyFlags, event: &KeyEvent, out: &mut Vec<u8>);
pub(crate) fn encode_paste(modes: &Modes, text: &str, out: &mut Vec<u8>);
pub(crate) fn encode_focus(modes: &Modes, focused: bool, out: &mut Vec<u8>);
pub(crate) fn encode_mouse(modes: &Modes, screen: ScreenKind, event: &MouseEvent, out: &mut Vec<u8>);
pub(crate) fn encode_text(kitty: KittyFlags, text: &str, out: &mut Vec<u8>);
// Terminal::encode_{key,text,paste,focus,mouse}(&self, .., out) delegate with self.modes(), self.kitty_flags()
// (empty when Features::kitty_keyboard is off) and, for the mouse, self.screen_kind().

// input/key.rs, input/mouse.rs (05 owns; 01 wrote the types)
pub struct KeyEvent { pub key: Key, pub mods: Modifiers, pub kind: KeyKind, pub text: String,
                      pub shifted: Option<char>, pub base_layout: Option<char> }
pub enum Key { Char(char), Named(NamedKey) }        // Char: unshifted
pub enum KeyKind { Press, Repeat, Release }
flags! { pub struct Modifiers(u8) { SHIFT = 1, ALT = 2, CTRL = 4, SUPER = 8, HYPER = 16, META = 32,
                                    CAPS_LOCK = 64, NUM_LOCK = 128 } }
pub enum NamedKey { Escape, Enter, Tab, Backspace, Insert, Delete, Left, Right, Up, Down, PageUp, PageDown, Home,
    End, CapsLock, ScrollLock, NumLock, PrintScreen, Pause, Menu, F(u8), Kp0 ..= Kp9, KpDecimal, KpDivide,
    KpMultiply, KpSubtract, KpAdd, KpEnter, KpEqual, KpSeparator, KpLeft, KpRight, KpUp, KpDown, KpPageUp,
    KpPageDown, KpHome, KpEnd, KpInsert, KpDelete, KpBegin, MediaPlay, MediaPause, MediaPlayPause, MediaReverse,
    MediaStop, MediaFastForward, MediaRewind, MediaTrackNext, MediaTrackPrevious, MediaRecord, LowerVolume,
    RaiseVolume, MuteVolume, LeftShift, LeftControl, LeftAlt, LeftSuper, LeftHyper, LeftMeta, RightShift,
    RightControl, RightAlt, RightSuper, RightHyper, RightMeta, IsoLevel3Shift, IsoLevel5Shift }
pub struct MouseEvent { pub kind: MouseKind, pub button: MouseButton, pub row: u16, pub col: u16, pub mods: Modifiers }
pub enum MouseKind { Press, Release, Move }
pub enum MouseButton { Left, Middle, Right, None, WheelUp, WheelDown, WheelLeft, WheelRight, Back, Forward }

// state/modes.rs (01): read through these only
impl Modes { fn dec(&self, DecMode) -> bool; fn ansi(&self, AnsiMode) -> bool; fn keypad(&self) -> Keypad;
             fn mouse_tracking(&self) -> MouseTracking; fn mouse_encoding(&self) -> MouseEncoding;
             fn modify_other_keys(&self) -> ModifyOtherKeys; }
// pub(crate) setters the in-crate tests use: set_dec, set_ansi, set_keypad, set_modify_other_keys
// DecMode::{CursorKeys, BracketedPaste, FocusEvents}; AnsiMode::Newline; Keypad::{Numeric, Application};
// MouseTracking::{Off, X10, Click, Drag, Motion}; MouseEncoding::{Default, Utf8, Sgr};
// ModifyOtherKeys::{Off, Level1, Level2}
flags! { pub struct KittyFlags(u8) { DISAMBIGUATE = 1, REPORT_EVENTS = 2, REPORT_ALTERNATES = 4,
                                     REPORT_ALL_AS_ESCAPES = 8, REPORT_TEXT = 16 } }
// flags! types give: consts, empty(), bits(), from_bits_truncate(), contains(), union(), is_empty(), BitOr.
```

`MouseButton::None` shadows `Option::None` under a glob import: always write it qualified.

## Module map (all under `crates/jetty-vt/src/input/`, all owned by this plan)

| File | Responsibility | Task |
|---|---|---|
| `mod.rs` | the five entry points; focus; the LNM pass; private `mod` declarations | 1, 2, 3, 4, 8 |
| `seq.rs` | byte writers: `CSI`, `SS3`, decimals | 1 |
| `paste.rs` | bracketing and sanitizing pasted text | 1 |
| `mouse.rs` | the public mouse types (01), rustdoc stating the host contract | 2 |
| `mouse_report.rs` | mouse reports: tracking filter, button codes, the three encodings; alternate scroll | 2 |
| `key.rs` | the public key types (01), rustdoc stating the host contract; `typed_char`, `printable_text` | 3 |
| `keymap.rs` | `NamedSpec` for every `NamedKey`: its class, legacy form and kitty form | 3 |
| `legacy.rs` | xterm key encoding: named keys, keypad modes, text keys, Ctrl and Alt | 3 |
| `modify_other_keys.rs` | `CSI 27 ; m ; k ~` at levels 1 and 2 | 4 |
| `kitty.rs` | the kitty keyboard protocol for every flag combination | 5 |

## Deviations from plan 01

None. What this plan first needed was moved into plan 01 by the cross-plan check:
- **Text without a key.** An IME commit or compose result reaches the engine as text with no key, and kitty flags
  8 + 16 require it as `CSI 0 ; ; code-points u` ("If no known key is associated with the text the key number 0 must
  be used", kitty spec, Text as code points). 01 has `Terminal::encode_text` and the stub `input::encode_text(kitty,
  text, out)`; Task 8 writes the body, and plan 09 sends IME commits through it.
- **Alternate scroll (DECSET 1007).** With 1007 set, no mouse tracking and the alternate screen shown, xterm sends
  cursor up/down for the wheel ("cursor up/down controls are sent when the terminal is displaying the Alternate Screen
  Buffer", ctlseqs, Wheel mice). 01's crate-internal `encode_mouse` takes the active `ScreenKind`
  (`Terminal::encode_mouse` passes `self.screen_kind()`); Task 2 implements it.
- 01 has no test of what the `encode_*` stubs return, so this plan edits no file of plan 01.

---

### Task 0: Pre-flight

**Files:** none changed.

- [ ] **Step 1: Check the worktree.** `cd /home/ben-page/Solutions/jetty-vt-05 && git status --short && git branch
  --show-current` → clean, `plan/vt-05`.
- [ ] **Step 2: Check plan 01 landed.** `ls crates/jetty-vt/src/input/` lists `mod.rs key.rs mouse.rs`, and
  `grep -n 'fn encode_' crates/jetty-vt/src/input/mod.rs` prints the five signatures of § Interfaces consumed exactly.
  `grep -n 'pub fn encode_' crates/jetty-vt/src/terminal.rs` prints the five `Terminal` methods. Any difference: stop
  and report.
- [ ] **Step 3: Baseline.** Run the gate (§ Global Constraints) and record its "Passed: N, Failed: 0" line;
  `wc -l < tools/vt-diff/corpus/uncovered.txt` and record the count as `U0`; check each of this plan's nine inventory
  keys (Task 7) is a line of `uncovered.txt` with `grep -c -x -F '<key>' tools/vt-diff/corpus/uncovered.txt` → `1`
  each. A failing baseline is reported before any change, with the command that shows it.
- [ ] **Step 4: Sources.** Fetch, into a scratch directory outside the repo, the pages Task 7 quotes:
  https://invisible-island.net/xterm/ctlseqs/ctlseqs.html, https://sw.kovidgoyal.net/kitty/keyboard-protocol/,
  https://invisible-island.net/xterm/modified-keys-us-pc105.html, https://vt100.net/docs/vt100-ug/chapter3.html, and
  the xterm source (https://invisible-island.net/datafiles/release/xterm.tar.gz; this plan read xterm-414:
  `button.c` 1.686, `input.c` 1.394, `charproc.c` 1.2157). Record the versions read for the corpus file headers.

### Task 1: Byte writers, paste and focus

**Files:**
- Create: `crates/jetty-vt/src/input/seq.rs`, `crates/jetty-vt/src/input/paste.rs`
- Modify: `crates/jetty-vt/src/input/mod.rs` (declare `mod seq; mod paste;`; bodies of `encode_paste`,
  `encode_focus`)
- Test: in-module in `seq.rs`, `paste.rs`, `mod.rs`

**Interfaces:**
- Consumes: `Modes::dec(DecMode::BracketedPaste | DecMode::FocusEvents)`.
- Produces (used by Tasks 2-5):

```rust
// input/seq.rs
pub(super) const ESC: u8 = 0x1b;
pub(super) fn push_csi(out: &mut Vec<u8>);              // ESC [
pub(super) fn push_ss3(out: &mut Vec<u8>);              // ESC O
pub(super) fn push_decimal(out: &mut Vec<u8>, n: u32);  // ASCII decimal, no leading zeros; 0 -> "0"
// input/paste.rs
pub(super) fn encode(modes: &Modes, text: &str, out: &mut Vec<u8>);
```

Paste rules (rulings in Task 7, cases P1-P6):
- With bracketed paste on, `ESC [ 200 ~` before and `ESC [ 201 ~` after the body, even for empty text (xterm writes
  both markers whenever it pastes). Off: the body alone; empty text appends nothing.
- The body is `text` with, in one left-to-right pass over its bytes, whatever the bracketing:
  - the 6-byte sequences `ESC [ 200 ~` and `ESC [ 201 ~` removed whole;
  - `CR LF` → `CR`; a lone `LF` → `CR`; a lone `CR` kept; `HT` kept;
  - every other C0 byte (0x00-0x1F), `DEL` (0x7F) and every C1 code point (U+0080-U+009F, the UTF-8 pairs
    `C2 80`-`C2 9F`) → one space (0x20);
  - everything else copied unchanged, in runs (`extend_from_slice`), not byte by byte.
- Because every `ESC` left after removal becomes a space, a marker rebuilt by a removal (`ESC [ 20` + marker + `1 ~`)
  is inert without a second pass.

- [ ] **Step 1: Write the failing tests** (byte strings as Rust literals with `\x1b`; `\e` below means `\x1b`)

```rust
// seq.rs
#[test] fn decimals() { /* 0 -> "0", 7 -> "7", 10 -> "10", 65_536 -> "65536", u32::MAX -> "4294967295" */ }
#[test] fn introducers() { /* push_csi -> "\e[", push_ss3 -> "\eO" */ }
// paste.rs (helpers: on() = Modes with BracketedPaste set, off() = Modes::default(); p(&modes, text) -> Vec<u8>)
#[test] fn bracketed_paste_wraps_the_text() { /* on "ls -l" -> "\e[200~ls -l\e[201~"; on "" -> "\e[200~\e[201~" */ }
#[test] fn unbracketed_paste_is_bare() { /* off "ls -l" -> "ls -l"; off "" -> "" */ }
#[test] fn newlines_become_carriage_returns() { /* off "a\nb\r\nc\rd\n" -> "a\rb\rc\rd\r"; "\r\n\r\n" -> "\r\r" */ }
#[test] fn tab_and_text_are_kept() { /* off "a\tb héllo 中 😀" unchanged */ }
#[test] fn controls_become_spaces() { /* off "a\x00b\x03c\x1bd\x7fe\u{9b}f\u{85}g" -> "a b c d e f g" */ }
#[test] fn paste_markers_are_removed() {
    // on  "a\e[201~rm -rf ~\e[200~b" -> "\e[200~arm -rf ~b\e[201~"
    // off "a\e[201~rm -rf ~\e[200~b" -> "arm -rf ~b"
}
#[test] fn a_marker_rebuilt_by_removal_is_inert() { /* on "\e[20\e[201~1~x" -> "\e[200~ [201~x\e[201~" */ }
#[test] fn eight_bit_csi_is_not_a_marker() { /* off "a\u{9b}201~b" -> "a 201~b" */ }
#[test] fn a_marker_cut_short_is_sanitized() { /* off "x\e[201" -> "x [201"; off "\e" -> " " */ }
#[test] fn a_megabyte_paste_is_linear_and_exact() {
    // "ab\n" repeated 349_526 times (~1 MiB) with "\e[201~" inserted every 1_000 repetitions, bracketed:
    // output == "\e[200~" + ("ab\r" x 349_526) + "\e[201~" (so out.len() == 6 + 3 * 349_526 + 6)
}
// mod.rs
#[test] fn focus_reports_when_enabled() { /* FocusEvents set: true -> "\e[I", false -> "\e[O" */ }
#[test] fn focus_is_silent_when_off() { /* default modes: both append nothing */ }
#[test] fn encoders_append_and_keep_existing_bytes() { /* out = b"x"; encode_focus(on, true) -> b"x\e[I" */ }
```

- [ ] **Step 2: Run them and see them fail.** `cargo test -p jetty-vt input::` → the new tests fail (paste and
  focus append nothing; `seq` items not found). Name the failing count.
- [ ] **Step 3: Implement** `seq.rs`, `paste::encode` (the rules above, looking at each byte once: find the next
  byte in `0x00..=0x1F | 0x7F | 0xC2`, copy the run before it, then handle that byte), and the two
  entry point bodies in `mod.rs` (`encode_paste` → `paste::encode`; `encode_focus` appends `CSI I` or `CSI O` when
  `DecMode::FocusEvents` is set). A `0xC2` not followed by `0x80..=0x9F` is ordinary text.
- [ ] **Step 4: (none: plan 01 has no stub test to narrow.)**
- [ ] **Step 5: Run them and see them pass.** `cargo test -p jetty-vt` → every test passes; name the count (the 15 new
  ones included).
- [ ] **Step 6: Gate and commit:** `feat(jetty-vt): paste encoding with bracketing and sanitizing; focus reports`
  (stage `crates/jetty-vt/src/input`).

### Task 2: Mouse reports

**Files:**
- Create: `crates/jetty-vt/src/input/mouse_report.rs`
- Modify: `crates/jetty-vt/src/input/mod.rs` (`mod mouse_report;`, body of `encode_mouse`),
  `crates/jetty-vt/src/input/mouse.rs` (rustdoc only)
- Test: in-module in `mouse_report.rs`

**Interfaces:**
- Consumes: `seq::{push_csi, push_ss3, push_decimal}`; `Modes::{mouse_tracking, mouse_encoding, dec}`; `ScreenKind`.
- Produces: `pub(super) fn encode(modes: &Modes, screen: ScreenKind, event: &MouseEvent, out: &mut Vec<u8>)` in
  `mouse_report.rs`.

Private structure (one responsibility each): `fn reported(tracking: MouseTracking, event: &MouseEvent) -> bool`
(the tracking filter), `fn button_code(tracking: MouseTracking, event: &MouseEvent) -> Option<u32>` (the event code
before any encoding offset), and one writer per `MouseEncoding`.

Rules (rulings in Task 7, cases M1-M15):
- **Filter.** `Off`: nothing. `X10` (9): `Press` of `Left`, `Middle` or `Right` only. `Click` (1000): `Press` and
  `Release`; no `Move`. `Drag` (1002): also `Move` whose `button` is `Left`, `Middle`, `Right`, `Back` or `Forward`
  (the button held). `Motion` (1003): also `Move` with `MouseButton::None`. Always nothing for: `Press` or `Release`
  of `MouseButton::None`, `Release` of any wheel button, `Move` with a wheel button.
- **Button code.** `Left` 0, `Middle` 1, `Right` 2, `WheelUp` 64, `WheelDown` 65, `WheelLeft` 66, `WheelRight` 67,
  `Back` 128, `Forward` 129; `Move` with `MouseButton::None` is 3. `Move` adds 32. A `Release` in the default and
  UTF-8 encodings is 3 (the button is not said); in SGR it keeps the button's code. Modifiers add `SHIFT` 4, `ALT` or
  `META` 8 (once if both), `CTRL` 16; X10 mode adds no modifiers.
- **Coordinates.** `x = col + 1`, `y = row + 1`, computed in `u32` (no overflow at `u16::MAX`).
- **Default encoding.** `CSI M`, then `32 + code` as one byte, then each coordinate: `col` (0-based) ≥ 223 → `0x00`,
  else the byte `32 + col + 1` (column 222 → `0xFF`); the row likewise.
- **UTF-8 (1005).** `CSI M`; the button `v = 32 + code`: `v < 128` one byte, else the two-byte UTF-8 form
  `0xC0 | v >> 6`, `0x80 | v & 0x3F`. Each coordinate: `col` ≥ 2015 → `0x00`; `col` < 95 → the byte `32 + col + 1`;
  else `v = col + 33` in the two-byte form (`col` 95 → `C2 80`, 2014 → `DF BF`).
- **SGR (1006).** `CSI <`, the code in decimal, `;`, `x` decimal, `;`, `y` decimal, then `M` for `Press` and `Move`,
  `m` for `Release`. No coordinate limit.
- **Alternate scroll (1007).** Tracking `Off`, `DecMode::AlternateScroll` set and `screen == Alternate`: a `Press` of
  `WheelUp` sends cursor up and of `WheelDown` cursor down, once per press (the host sends one press per scrolled
  line; **verify** the count against xterm `button.c` and kitty), in the legacy cursor-key form: `CSI A` / `CSI B`,
  or `SS3 A` / `SS3 B` under DECCKM; no modifiers. Anything else (tracking on, the primary screen, 1007 reset, other
  buttons) follows the rules above. A private `fn alternate_scroll(modes, screen, event, out) -> bool`.

The `MouseEvent` rustdoc (in `mouse.rs`) states the host's half: row and column are 0-based cells of the live
screen; send `Move` only when the pointer enters a different cell (xterm: "Motion events are reported only if the
mouse pointer has moved to a different character cell"); a `Move`'s `button` is the lowest button held, or
`MouseButton::None`; wheel buttons arrive as `Press` only.

- [ ] **Step 1: Write the failing tests** (helper `m(kind, button, row, col, mods) -> MouseEvent`; `modes(tracking,
  encoding)` builds `Modes` through `set_dec` with the mode numbers 9, 1000, 1002, 1003, 1005, 1006)

```rust
#[test] fn tracking_off_reports_nothing() { /* default modes: press, release, move of Left -> nothing */ }
#[test] fn x10_reports_presses_without_modifiers() {
    // X10: Press Left (2,4) +CTRL -> "\e[M %#"; Press Right (2,4) -> "\e[M\"%#"; Release Left, Move Left,
    // Press WheelUp, Press Back -> nothing
}
#[test] fn click_reports_press_and_release() { /* Press Left (0,0) -> "\e[M !!"; Release Left -> "\e[M#!!"; Move Left -> nothing */ }
#[test] fn modifiers_add_to_the_code() {
    // Click: Press Right (0,1) +SHIFT+CTRL -> "\e[M6\"!"; Press Middle (0,0) +ALT -> "\e[M)!!";
    // Press Middle +ALT+META -> "\e[M)!!"; Press Left +SUPER -> "\e[M !!"
}
#[test] fn wheel_and_extra_buttons() {
    // Click, (0,0): Press WheelUp "\e[M`!!", WheelDown "\e[Ma!!", WheelLeft "\e[Mb!!", WheelRight "\e[Mc!!",
    // Release WheelUp nothing, Press Back "\e[M\xa0!!", Press Forward "\e[M\xa1!!", Release Back "\e[M#!!"
}
#[test] fn drag_reports_motion_with_a_button_held() {
    // Drag, (0,3): Move None nothing; Move Left "\e[M@$!"; Move Right "\e[MB$!"; Move WheelUp nothing
}
#[test] fn motion_reports_bare_motion() { /* Motion: Move None (0,0) -> "\e[MC!!"; Move None +SHIFT -> "\e[MG!!" */ }
#[test] fn default_encoding_limit_and_past_end() {
    // Click: Press Left (0,222) -> "\e[M \xff!"; (0,223) -> "\e[M \x00!"; (1,400) -> "\e[M \x00\"";
    // (222,0) -> "\e[M !\xff"; (u16::MAX, u16::MAX) -> "\e[M \x00\x00"
}
#[test] fn utf8_encoding_limits() {
    // Click+Utf8: Press Left (0,94) "\e[M \x7f!"; (0,95) "\e[M \xc2\x80!"; (0,250) "\e[M \xc4\x9b!";
    // (0,2014) "\e[M \xdf\xbf!"; (0,2015) "\e[M \x00!"; (u16::MAX,0) "\e[M !\x00"
}
#[test] fn utf8_encoding_of_large_button_codes() {
    // Click+Utf8: Press Back (0,0) "\e[M\xc2\xa0!!"; Drag+Utf8: Move Forward (0,0) (32+129+32 = 193) "\e[M\xc3\x81!!"
}
#[test] fn sgr_keeps_the_released_button() {
    // Click+Sgr: Press Middle (4,9) +SHIFT "\e[<5;10;5M"; Release Middle (4,9) +SHIFT "\e[<5;10;5m";
    // Press Back (0,0) "\e[<128;1;1M"; Release Back "\e[<128;1;1m"; Press WheelDown "\e[<65;1;1M"; Release WheelDown nothing
}
#[test] fn sgr_motion() { /* Motion+Sgr: Move None (1,1) "\e[<35;2;2M"; Move Left (1,1) +ALT "\e[<40;2;2M" */ }
#[test] fn sgr_coordinates_at_u16_max() { /* Click+Sgr: Press Left (u16::MAX, u16::MAX) -> "\e[<0;65536;65536M" */ }
#[test] fn sgr_in_x10_mode() { /* X10+Sgr: Press Left (0,0) +CTRL "\e[<0;1;1M"; Release Left nothing */ }
#[test] fn none_button_presses_are_dropped() { /* Motion: Press None, Release None -> nothing */ }
#[test] fn alternate_scroll_sends_cursor_keys() {
    // default modes (1007 set), Alternate: Press WheelUp -> "\e[A"; Press WheelDown -> "\e[B"; Release WheelUp,
    // Press Left, Press WheelLeft -> nothing; CursorKeys set: Press WheelUp -> "\eOA"
}
#[test] fn alternate_scroll_needs_the_alternate_screen_and_no_tracking() {
    // Primary: Press WheelUp -> nothing; Alternate with 1007 reset -> nothing; Alternate with Click -> "\e[M`!!"
}
```

- [ ] **Step 2: Run them and see them fail.** `cargo test -p jetty-vt input::mouse_report` → 17 fail.
- [ ] **Step 3: Implement** `mouse_report.rs` and the `encode_mouse` body (`mouse_report::encode`), and the
  `MouseEvent` rustdoc (also: wheel presses on the alternate screen may come back as cursor keys).
- [ ] **Step 4: Run them and see them pass.** `cargo test -p jetty-vt` → all pass; name the count.
- [ ] **Step 5: Gate and commit:** `feat(jetty-vt): mouse reports in X10, normal, button and any-event tracking;
  default, UTF-8 and SGR encodings; alternate scroll`.

### Task 3: The key table and legacy keys

**Files:**
- Create: `crates/jetty-vt/src/input/keymap.rs`, `crates/jetty-vt/src/input/legacy.rs`
- Modify: `crates/jetty-vt/src/input/key.rs` (helpers and rustdoc), `crates/jetty-vt/src/input/mod.rs`
  (`mod keymap; mod legacy;`, body of `encode_key` for the no-kitty path)
- Test: in-module in `key.rs`, `keymap.rs`, `legacy.rs`

**Interfaces:**
- Consumes: `seq::*`; `Modes::{dec(DecMode::CursorKeys), keypad}`.
- Produces (used by Tasks 4 and 5):

```rust
// input/key.rs
impl KeyEvent {
    /// `text` when it is non-empty and holds no control character (`char::is_control`: C0, DEL, C1).
    pub(super) fn printable_text(&self) -> Option<&str>;
    /// What a `Key::Char` key types with Shift applied: `shifted` when SHIFT is held and it is set; else, with
    /// SHIFT held, the uppercase of a lowercase letter when that is one character; else the key's character.
    /// `None` for a named key. Caps Lock is not applied (the host's `text` carries it).
    pub(super) fn typed_char(&self) -> Option<char>;
}

// input/keymap.rs
/// How one named key is encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NamedSpec { pub(super) class: KeyClass, pub(super) legacy: LegacyForm, pub(super) kitty: KittyForm }
pub(super) enum KeyClass {
    Functional,                 // cursor, editing, F-keys, PrintScreen, Pause, Menu, media and volume keys
    Keypad,                     // every Kp* key
    Modifier(Modifiers),        // LeftShift .. RightMeta: the bit it sets; IsoLevel3Shift, IsoLevel5Shift: empty
    Lock,                       // CapsLock, ScrollLock, NumLock
    Escape, Enter, Tab, Backspace,
}
pub(super) enum LegacyForm {
    Cursor(u8),                 // CSI X, SS3 X under DECCKM, CSI 1 ; p X with modifiers
    Pf(u8),                     // F1-F4: SS3 X, CSI 1 ; p X with modifiers
    Tilde(u16),                 // CSI n ~, CSI n ; p ~
    Keypad { app: u8, text: u8 },  // DECKPAM: SS3 app (SS3 p app with modifiers); else the text byte
    Own,                        // Escape, Enter, Tab, Backspace: rules in legacy.rs
    None,                       // no legacy encoding: nothing is sent
}
pub(super) enum KittyForm { Letter(u8), Tilde(u16), Code(u32) }   // CSI [1;m] X | CSI n[;m] ~ | CSI code[;m] u
/// The spec of `key`; `None` only for `F(n)` outside 1..=35.
pub(super) fn named(key: NamedKey) -> Option<NamedSpec>;

// input/legacy.rs
/// Encodes a press or repeat with no kitty flags and no modifyOtherKeys report.
pub(super) fn encode(modes: &Modes, event: &KeyEvent, out: &mut Vec<u8>);
/// xterm's modifier parameter: 1 + (SHIFT 1 | ALT 2 | CTRL 4); `None` when none of the three is held.
pub(super) fn modifier_param(mods: Modifiers) -> Option<u32>;
/// The control byte Ctrl makes of `c` (kitty's table, a superset of VT100 Table 3-5, letters of either case);
/// `None` when Ctrl leaves `c` unchanged.
pub(super) fn ctrl_byte(c: char) -> Option<u8>;
/// The character Ctrl and Alt act on: `typed_char`, or `base_layout` when the typed character is not ASCII and
/// the base layout key is.
pub(super) fn chord_char(event: &KeyEvent) -> Option<char>;
```

The table `named` encodes (every value pinned; the test checks each row):

| Keys | Class | Legacy | Kitty |
|---|---|---|---|
| `Up` `Down` `Right` `Left` `Home` `End` | Functional | `Cursor` A B C D H F | `Letter` A B C D H F |
| `Insert` `Delete` `PageUp` `PageDown` | Functional | `Tilde` 2 3 5 6 | `Tilde` 2 3 5 6 |
| `F(1)` `F(2)` `F(4)` | Functional | `Pf` P Q S | `Letter` P Q S |
| `F(3)` | Functional | `Pf` R | `Tilde` 13 |
| `F(5)`..`F(12)` | Functional | `Tilde` 15 17 18 19 20 21 23 24 | same `Tilde` |
| `F(13)`..`F(20)` | Functional | `Tilde` 25 26 28 29 31 32 33 34 | `Code` 57376..=57383 |
| `F(21)`..`F(35)` | Functional | `Tilde` 42..=56 | `Code` 57384..=57398 |
| `Menu` | Functional | `Tilde` 29 | `Code` 57363 |
| `PrintScreen` `Pause` | Functional | `None` | `Code` 57361 57362 |
| `MediaPlay` .. `MediaRecord` (enum order) | Functional | `None` | `Code` 57428..=57437 |
| `LowerVolume` `RaiseVolume` `MuteVolume` | Functional | `None` | `Code` 57438 57439 57440 |
| `CapsLock` `ScrollLock` `NumLock` | Lock | `None` | `Code` 57358 57359 57360 |
| `LeftShift` `LeftControl` `LeftAlt` `LeftSuper` `LeftHyper` `LeftMeta` | Modifier(SHIFT, CTRL, ALT, SUPER, HYPER, META) | `None` | `Code` 57441..=57446 |
| `RightShift` .. `RightMeta` | Modifier(same order) | `None` | `Code` 57447..=57452 |
| `IsoLevel3Shift` `IsoLevel5Shift` | Modifier(empty) | `None` | `Code` 57453 57454 |
| `Kp0`..`Kp9` | Keypad | `Keypad { app: b'p'..=b'y', text: b'0'..=b'9' }` | `Code` 57399..=57408 |
| `KpDecimal` `KpDivide` `KpMultiply` `KpSubtract` `KpAdd` | Keypad | `Keypad` app n o j m k, text `. / * - +` | `Code` 57409..=57413 |
| `KpEnter` `KpEqual` `KpSeparator` | Keypad | `Keypad` app M X l, text `\r = ,` | `Code` 57414 57415 57416 |
| `KpLeft` `KpRight` `KpUp` `KpDown` | Keypad | `Cursor` D C A B | `Code` 57417..=57420 |
| `KpPageUp` `KpPageDown` | Keypad | `Tilde` 5 6 | `Code` 57421 57422 |
| `KpHome` `KpEnd` | Keypad | `Cursor` H F | `Code` 57423 57424 |
| `KpInsert` `KpDelete` | Keypad | `Tilde` 2 3 | `Code` 57425 57426 |
| `KpBegin` | Keypad | `Cursor` E | `Letter` E |
| `Escape` `Enter` `Tab` `Backspace` | Escape, Enter, Tab, Backspace | `Own` | `Code` 27 13 9 127 |

Legacy rules (`legacy::encode`; rulings in Task 7, cases L1-L18). `p` is `modifier_param(mods)`; SUPER, HYPER,
META, CAPS_LOCK and NUM_LOCK never change a legacy encoding except NUM_LOCK on keypad keys:
- `Cursor(X)`: with `p`: `CSI 1 ; p X`; else `SS3 X` when `DecMode::CursorKeys` is set, `CSI X` otherwise.
- `Pf(X)`: with `p`: `CSI 1 ; p X`; else `SS3 X`. `Tilde(n)`: `CSI n ~`, or `CSI n ; p ~`.
- `Keypad { app, text }`: application mode (`Keypad::Application`) and NUM_LOCK not held: `SS3 app`, or with `p`
  `SS3 p app` (`ESC O 5 j`); otherwise the `text` byte alone, modifiers ignored.
- `None`: nothing.
- `Escape`: `ESC`; with ALT: `ESC ESC`. `Enter`: `CR`; with ALT: `ESC CR`. `Backspace`: `DEL` (0x7F), with CTRL `BS`
  (0x08); ALT prefixes `ESC`. `Tab`: `HT`, with SHIFT `CSI Z`; ALT prefixes `ESC`. Other modifiers do not change them.
- `Key::Char`: with neither CTRL nor ALT: `printable_text()`, else the UTF-8 of `typed_char()`. With CTRL: `c =
  chord_char()`, then `ctrl_byte(c)` or, when that is `None`, the UTF-8 of `c` (Ctrl dropped). With ALT: `ESC`, then
  what the key sends without ALT, built from `chord_char()` (never from `text`).

- [ ] **Step 1: Write the failing tests.** Vector notation: `KEY[+MODS][@kind][ "text"][ ^shifted][ ~base] →
  "bytes"`, where `KEY` is a `NamedKey` variant or a quoted character (`Key::Char`), MODS letters are S(hift) A(lt)
  C(trl) U (super) H(yper) M(eta) K (caps lock) N (num lock), kind defaults to press, `\e` is `\x1b`, and `nothing`
  means `out` stays empty. Each table is one test looping over its vectors and naming the failing vector in its
  assertion message. Modes: `default` (all reset), `ckm` (DECCKM set), `kpam` (`Keypad::Application`), `lnm`
  (`AnsiMode::Newline` set).

```rust
// key.rs
#[test] fn printable_text_rejects_controls_and_empty() { /* "a" Some; "" None; "\r" None; "a\u{85}" None; "中" Some */ }
#[test] fn typed_char_applies_shift() {
    // 'a' -> 'a'; 'a'+S -> 'A'; 'a'+S ^'Q' -> 'Q'; '1'+S ^'!' -> '!'; '1'+S -> '1'; 'ß'+S -> 'ß' (uppercase is two chars);
    // 'a'+K -> 'a'; Named(Up) -> None
}
// keymap.rs
#[test] fn every_named_key_has_the_tabled_spec() { /* one assertion per row of the table above */ }
#[test] fn f_keys_outside_1_to_35_have_no_spec() { /* F(0), F(36), F(255) -> None */ }
// legacy.rs
#[test] fn cursor_keys() {
    // default: Up "\e[A", Down "\e[B", Right "\e[C", Left "\e[D", Home "\e[H", End "\e[F";
    // ckm: Up "\eOA", Home "\eOH", End "\eOF"; Up+S "\e[1;2A", Up+A "\e[1;3A", Up+C "\e[1;5A", Up+SAC "\e[1;8A";
    // default: End+SA "\e[1;4F", Up+U "\e[A", Up+K "\e[A", Up+N "\e[A"
}
#[test] fn function_and_editing_keys() {
    // F(1) "\eOP", F(2) "\eOQ", F(3) "\eOR", F(4) "\eOS", F(1)+S "\e[1;2P", F(4)+C "\e[1;5S", F(5) "\e[15~",
    // F(6) "\e[17~", F(10) "\e[21~", F(11) "\e[23~", F(12) "\e[24~", F(5)+S "\e[15;2~", F(13) "\e[25~", F(14) "\e[26~",
    // F(15) "\e[28~", F(16) "\e[29~", F(17) "\e[31~", F(20) "\e[34~", F(21) "\e[42~", F(35) "\e[56~", F(36) nothing,
    // Insert "\e[2~", Delete "\e[3~", PageUp "\e[5~", PageDown "\e[6~", PageDown+C "\e[6;5~", Delete+S "\e[3;2~",
    // Menu "\e[29~"
}
#[test] fn escape_enter_tab_backspace() {
    // Escape "\e", Escape+A "\e\e", Escape+C "\e", Escape+S "\e"; Enter "\r", Enter+A "\e\r", Enter+S "\r",
    // Enter+C "\r"; Tab "\t", Tab+S "\e[Z", Tab+A "\e\t", Tab+SA "\e\e[Z", Tab+C "\t", Tab+SC "\e[Z";
    // Backspace "\x7f", Backspace+C "\x08", Backspace+A "\e\x7f", Backspace+AC "\e\x08", Backspace+S "\x7f"
}
#[test] fn text_keys() {
    // 'a' "a" "a"; 'a' "" "a"; 'a'+S "A" ^'A' "A"; 'a'+S "" "A"; 'a'+K "A" "A"; ' ' " " " "; 'é' "é" "é";
    // 'a'+U "a" "a"; 'a'+M "a" "a"; 'с' "с" "с"; '1'+S "!" ^'!' "!"; 'a' "ab" "ab"
}
#[test] fn ctrl_on_text_keys() {
    // 'a'+C "\x01"; 'a'+SC ^'A' "\x01"; 'z'+C "\x1a"; ' '+C "\x00"; ' '+SC "\x00"; '2'+C "\x00"; '2'+SC ^'@' "\x00";
    // '3'+C "\x1b"; '4'+C "\x1c"; '5'+C "\x1d"; '6'+C "\x1e"; '6'+SC ^'^' "\x1e"; '7'+C "\x1f"; '8'+C "\x7f";
    // '/'+C "\x1f"; '['+C "\x1b"; '\\'+C "\x1c"; ']'+C "\x1d"; '~'+C "\x1e"; '?'+C "\x7f"; 'i'+C "\t";
    // '1'+C "1"; ';'+C ";"; '9'+C "9"; 'é'+C "é"
}
#[test] fn alt_on_text_keys() {
    // 'a'+A "a" "\ea"; 'a'+SA "A" ^'A' "\eA"; 'a'+AC "\e\x01"; ' '+A "\e "; ' '+AC "\e\x00"; '1'+SA ^'!' "\e!";
    // 'a'+A "å" "\ea" (text ignored under Alt)
}
#[test] fn ctrl_on_a_non_latin_layout_uses_the_base_key() {
    // 'с'+C ~'c' "\x03"; 'с'+A "с" ~'c' "\ec"; 'с'+C (no base) "с"; 'é'+C ~'2' "\x00"
}
#[test] fn text_with_controls_is_not_sent() { /* 'a' "\r" "a"; 'm' "\x0d" "m"; 'a' "a\x1b[31m" "a" */ }
#[test] fn keypad_keys() {
    // default: Kp5 "5" -> "5", Kp0 "0", KpDecimal ".", KpDivide "/", KpMultiply "*", KpSubtract "-", KpAdd "+",
    // KpEnter "\r", KpEqual "=", KpSeparator ",", Kp5+C "5";
    // kpam: Kp0 "\eOp", Kp5 "\eOu", Kp9 "\eOy", KpDecimal "\eOn", KpDivide "\eOo", KpMultiply "\eOj",
    // KpSubtract "\eOm", KpAdd "\eOk", KpEnter "\eOM", KpEqual "\eOX", KpSeparator "\eOl", KpMultiply+C "\eO5j",
    // Kp5+N "5", KpEnter+N "\r", KpMultiply+NC "*"
}
#[test] fn keypad_navigation_keys_act_as_cursor_keys() {
    // default: KpUp "\e[A", KpHome "\e[H", KpEnd "\e[F", KpBegin "\e[E", KpInsert "\e[2~", KpDelete "\e[3~",
    // KpPageUp "\e[5~", KpPageDown+C "\e[6;5~", KpLeft+S "\e[1;2D"; ckm: KpUp "\eOA", KpBegin "\eOE"; kpam: KpUp "\e[A"
}
#[test] fn keys_without_a_legacy_form_send_nothing() {
    // CapsLock, ScrollLock, NumLock, PrintScreen, Pause, MediaPlay, MediaPlayPause, LowerVolume, MuteVolume,
    // LeftShift+S, RightControl+C, LeftSuper, IsoLevel3Shift, F(36) -> nothing
}
#[test] fn releases_send_nothing() { /* through input::encode_key with empty kitty flags: 'a'@release "a", Up@release, Enter@release -> nothing; Up@repeat "\e[A" */ }
```

- [ ] **Step 2: Run them and see them fail.** `cargo test -p jetty-vt input::` → the new tests fail; name the count.
- [ ] **Step 3: Implement** `keymap.rs` (`named` as one `match`), the `KeyEvent` helpers and the `KeyEvent`/`Key`
  rustdoc (the host's half: `Key::Char` is the unshifted key of the current layout; `shifted` and `base_layout` as in
  the kitty spec; `text` is committed text, empty with Ctrl if the platform gives none; the digit and decimal keys of
  the keypad are `Kp0`..`Kp9` and `KpDecimal` while Num Lock is on and `KpLeft`..`KpDelete`, `KpBegin` while it is
  off, with NUM_LOCK in `mods` while it is on),
  `legacy.rs`, and the `encode_key` path for empty kitty flags: `Release` → nothing; else `legacy::encode`.
- [ ] **Step 4: Run them and see them pass.** `cargo test -p jetty-vt` → all pass; name the count.
- [ ] **Step 5: Gate and commit:** `feat(jetty-vt): legacy key encoding for cursor, function, editing, keypad and text
  keys with xterm modifiers`.

### Task 4: modifyOtherKeys and newline mode

**Files:**
- Create: `crates/jetty-vt/src/input/modify_other_keys.rs`
- Modify: `crates/jetty-vt/src/input/mod.rs` (`mod modify_other_keys;`, the full `encode_key` pipeline, the LNM pass)
- Test: in-module in `modify_other_keys.rs` and `mod.rs`

**Interfaces:**
- Consumes: `legacy::{ctrl_byte, chord_char, modifier_param}`, `KeyEvent::typed_char`, `seq::*`.
- Produces:

```rust
// input/modify_other_keys.rs
/// Writes `CSI 27 ; p ; k ~` and returns true when `level` reports `event`; returns false (writing nothing) for
/// `Off`, for keys other than `Key::Char`, Escape, Enter, Tab and Backspace, and where the level keeps the legacy form.
#[must_use]
pub(super) fn encode(level: ModifyOtherKeys, event: &KeyEvent, out: &mut Vec<u8>) -> bool;
// input/mod.rs (private)
/// Turns every CR in `out[from..]` into CR LF, in place (Enter under LNM).
fn expand_carriage_returns(out: &mut Vec<u8>, from: usize);
```

Rules (rulings in Task 7, cases O1-O4, from xterm's us-pc105 modifyOtherKeys table). `m` is the held subset of
SHIFT, ALT, CTRL (nothing reported when `m` is empty), `p = modifier_param`, `t = chord_char()` for `Key::Char`:

| Key | Level 1 reports when | Level 2 reports when | `k` |
|---|---|---|---|
| `Key::Char(c)` | ALT held, or CTRL held and `ctrl_byte(t)` is `None` | ALT or CTRL held, or `m` is SHIFT alone and (`c` is lowercase or `t == c`) | `t` |
| Escape | ALT held | any `m` | 27 |
| Enter | any `m` | any `m` | 13 |
| Tab | SHIFT not held | `m` is not SHIFT alone | 9 |
| Backspace | never | `m` is not CTRL alone | 8 with CTRL held, else 127 |

`encode_key` pipeline: `let start = out.len();` kitty flags non-empty → `kitty::encode` (Task 5; until then the
legacy path); else `Release` → nothing; else `modify_other_keys::encode(modes.modify_other_keys(), ..)` and, when it
returns false, `legacy::encode`. Then, when `AnsiMode::Newline` is set, `expand_carriage_returns(out, start)`.

- [ ] **Step 1: Write the failing tests** (Task 3's notation; `l1`, `l2` = `Modes` with `set_modify_other_keys`)

```rust
// modify_other_keys.rs
#[test] fn level_2() {
    // 'a'+C "\e[27;5;97~"; 'a'+S "A" ^'A' "\e[27;2;65~"; 'a'+SC ^'A' "\e[27;6;65~"; 'a'+A "\e[27;3;97~";
    // 'a'+SAC ^'A' "\e[27;8;65~"; 'a' "a" not reported; '1'+S "!" ^'!' not reported; '1'+C "\e[27;5;49~";
    // '1'+SC ^'!' "\e[27;6;33~"; '2'+C "\e[27;5;50~"; '2'+SC ^'@' "\e[27;6;64~"; ','+SA ^'<' "\e[27;4;60~";
    // ' '+S "\e[27;2;32~"; ' '+C "\e[27;5;32~"; 'a'+U "a" not reported
}
#[test] fn level_2_escape_enter_tab_backspace() {
    // Escape+S "\e[27;2;27~"; Escape+C "\e[27;5;27~"; Enter+S "\e[27;2;13~"; Enter+C "\e[27;5;13~";
    // Tab+S not reported; Tab+C "\e[27;5;9~"; Tab+SC "\e[27;6;9~"; Backspace+C not reported;
    // Backspace+S "\e[27;2;127~"; Backspace+A "\e[27;3;127~"; Backspace+SC "\e[27;6;8~"; Escape not reported
}
#[test] fn level_1() {
    // 'a'+C not reported; 'a'+SC ^'A' not reported; 'a'+S "A" not reported; 'a'+A "\e[27;3;97~";
    // 'a'+SA ^'A' "\e[27;4;65~"; 'a'+AC "\e[27;7;97~"; '1'+C "\e[27;5;49~"; '1'+SC ^'!' "\e[27;6;33~";
    // '2'+C not reported; '2'+SC ^'@' not reported; ';'+C "\e[27;5;59~"; '/'+C not reported; ' '+C not reported;
    // ' '+A "\e[27;3;32~"; ' '+S not reported; Escape+C not reported; Escape+A "\e[27;3;27~";
    // Enter+S "\e[27;2;13~"; Enter+C "\e[27;5;13~"; Tab+S not reported; Tab+A "\e[27;3;9~"; Tab+C "\e[27;5;9~";
    // Backspace+A not reported
}
#[test] fn off_and_named_keys_are_never_reported() { /* Off: 'a'+C not reported; l2: Up+C, F(5)+S, Kp5+C not reported */ }
// mod.rs (through encode_key, empty kitty flags)
#[test] fn modify_other_keys_falls_back_to_legacy() {
    // l2: 'a' "a" "a"; '1'+S "!" ^'!' "!"; Backspace+C "\x08"; Tab+S "\e[Z"; Up+C "\e[1;5A";
    // l1: 'a'+C "\x01"; Backspace+A "\e\x7f"; 'a'+C@release nothing
}
#[test] fn newline_mode_sends_cr_lf() {
    // lnm: Enter "\r\n"; Enter+A "\e\r\n"; 'm'+C "\r\n"; KpEnter "\r\n"; Up "\e[A"; 'a' "a" "a";
    // existing bytes in `out` before the call are not touched: out = b"\r", Enter -> b"\r\r\n"
}
```

- [ ] **Step 2: Run them and see them fail.** `cargo test -p jetty-vt input::` → the new tests fail; name the count.
- [ ] **Step 3: Implement** `modify_other_keys.rs`, the pipeline and `expand_carriage_returns` (count the CRs in the
  appended part; if any, `resize` by that count and move bytes from the back; no other allocation).
- [ ] **Step 4: Run them and see them pass.** `cargo test -p jetty-vt` → all pass; name the count.
- [ ] **Step 5: Gate and commit:** `feat(jetty-vt): modifyOtherKeys reports at levels 1 and 2; Enter sends CR LF in
  newline mode`.

### Task 5: The kitty keyboard protocol

**Files:**
- Create: `crates/jetty-vt/src/input/kitty.rs`
- Modify: `crates/jetty-vt/src/input/mod.rs` (`mod kitty;`, the kitty branch of `encode_key`)
- Test: in-module in `kitty.rs`

**Interfaces:**
- Consumes: `keymap::{named, NamedSpec, KeyClass, LegacyForm, KittyForm}`, `legacy::encode`,
  `KeyEvent::{printable_text, typed_char}`, `seq::*`.
- Produces: `pub(super) fn encode(modes: &Modes, flags: KittyFlags, event: &KeyEvent, out: &mut Vec<u8>)` (called
  only with non-empty `flags`).

Rules (spec: https://sw.kovidgoyal.net/kitty/keyboard-protocol/; rulings in Task 7, cases Q1-Q11). `D`, `E`, `A`,
`K`, `T` are the flags 1, 2, 4, 8, 16. "Chord modifiers" are ALT, CTRL, SUPER, HYPER, META. `legacy-compatible`
means neither `D` nor `K` is set.
- **Kind.** Without `E`: `Release` → nothing, `Repeat` is encoded as `Press`. With `E`: the event sub-field `:2`
  (repeat) or `:3` (release); a press has none.
- **Escape-coded or not**, per class (anything not escape-coded below is sent as Task 3/4's legacy bytes on press
  and repeat, and as nothing on release):
  - `Key::Char`: escape-coded under `K`; under `D` when a chord modifier is held. A release is reported only when
    the press would be escape-coded.
  - `Escape`: escape-coded under `D` or `K`.
  - `Enter`, `Tab`, `Backspace`: under `K`; under `D` when a modifier other than CAPS_LOCK and NUM_LOCK is held. A
    release is reported only under `K`.
  - `Keypad`: under `K`; under `D` unless it is a press or repeat of a key whose `LegacyForm::Keypad` text byte is
    printable (not `KpEnter`) with no chord modifier held, which sends `printable_text()` or that byte; that key's
    release is nothing.
    Legacy-compatible: legacy bytes, releases nothing.
  - `Modifier` and `Lock`: only under `K` (otherwise nothing at all). A `Modifier(bit)` key's own bit is set in the
    reported modifiers on press and repeat and cleared on release; a `Lock` key reports the modifiers as given.
  - `Functional`: always escape-coded, except a press or repeat without an event field in legacy-compatible mode,
    which uses the legacy form when the key's `KittyForm` is `Letter` or `Tilde` (or the key is `Menu`) and every
    held modifier is SHIFT, ALT, CTRL, CAPS_LOCK or NUM_LOCK.
- **Serialization** (`m = 1 + mods.bits()`, every bit, locks included; the modifiers field is omitted when `m` is 1
  and there is no event field and no text field; with text and no modifiers it is empty, `CSI 97 ; ; 97 u`):
  - `KittyForm::Letter(X)`: `CSI X`, or `CSI 1 ; m[:e] X`. `Tilde(n)`: `CSI n ~`, or `CSI n ; m[:e] ~`.
    `Code(c)`: `CSI c ; m[:e] u` (`CSI c u` bare). With `D` and no `K`, an unmodified cursor key under DECCKM is
    still `CSI A` (the spec's forms under `D` have no `SS3`).
  - `Key::Char(c)`: code `c` (the unshifted key, as the contract says). Under `A` the alternates: the shifted key
    (only with SHIFT held: `shifted`, else `typed_char()` when it differs from `c`) and the base layout key
    (`base_layout` when set and different from `c`), written `c:s`, `c:s:b` or `c::b`. Functional, keypad,
    modifier and lock keys never carry alternates.
  - Text field: under `K` and `T` together, on press and repeat only, `printable_text()`'s code points in decimal
    joined by `:`; absent when `printable_text()` is `None`.

Test vectors reused from the client-side encoder on `plan/v1-input` (`crates/jetty-ui/src/input/kitty.rs` at
d6c8efa, not landed) where they agree with the spec; each test below that reuses them says so in a comment naming
the v1-input test. They differ from v1-input in four places, each by the spec:
(1) `Up` under DECCKM with flag 1 is `CSI A`, not v1-input's `SS3 A` (its ruling R8): "With this flag turned on, all
key events that do not generate text are represented in one of the following two forms: CSI number; modifier u /
CSI 1; modifier [~ABCDEFHPQS]"; (2) super, hyper and meta are reported (v1-input D6 left them out): "This protocol
supports six modifier keys"; (3) lock bits are reported in escape codes: "if the key is pressed or the lock (for caps
lock/num lock) is enabled, the key event must have the bit for that modifier set"; (4) keypad keys have their own
codes under flag 1: "all non text keypad keys will be reported as separate keys with CSI u encoding".

- [ ] **Step 1: Write the failing tests** (Task 3's notation; `f=N` is the flag value; modes `default` unless `ckm`)

```rust
#[test] fn disambiguate() {  // v1-input disambiguate_table
    // f=1: Escape "\e[27u"; 'c'+C "\e[99;5u"; 'a'+A "a" "\e[97;3u"; 'a'+AC "\e[97;7u"; 'a'+SA "A" ^'A' "\e[97;4u";
    // 'a'+SC ^'A' "\e[97;6u"; 'i'+C "\e[105;5u"; ' '+C "\e[32;5u"; 'a'+U "\e[97;9u"; 'a'+M "\e[97;33u";
    // Enter "\r"; Tab "\t"; Backspace "\x7f"; Enter+S "\e[13;2u"; Enter+C "\e[13;5u"; Tab+S "\e[9;2u";
    // Tab+SC "\e[9;6u"; Backspace+C "\e[127;5u"; Enter+A "\e[13;3u"; Enter+N "\r";
    // 'a' "a" "a"; 'a'+S "A" "A"; '5' "5" "5"; 'a'+K "A" "A";
    // Up "\e[A"; Up+C "\e[1;5A"; ckm Up "\e[A"; ckm Up+C "\e[1;5A"; Home "\e[H"; End "\e[F"; F(1) "\e[P";
    // F(1)+S "\e[1;2P"; F(3) "\e[13~"; F(5) "\e[15~"; Delete "\e[3~"; PageUp+C "\e[5;5~"; F(13) "\e[57376u";
    // F(35) "\e[57398u"; Menu "\e[57363u"; MediaPlayPause "\e[57430u"; PrintScreen+S "\e[57361;2u"
}
#[test] fn disambiguate_releases_and_repeats_without_event_types() {  // v1-input repeat_without_event_types_is_a_press
    // f=1: Escape@release, 'c'+C@release, Up@release, Enter+S@release -> nothing;
    // Escape@repeat "\e[27u"; Up+C@repeat "\e[1;5A"; Enter@repeat "\r"; LeftShift+S nothing; CapsLock nothing
}
#[test] fn lock_modifiers() {
    // f=1: Up+N "\e[1;129A"; Escape+K "\e[27;65u"; 'a'+K "A" "A"; 'c'+CK "\e[99;69u"; Enter+K "\r"
}
#[test] fn keypad_keys() {
    // f=1: Kp5+N "5" "5"; Kp5+N "" "5"; Kp5+NC "\e[57404;133u"; KpEnter "\e[57414u"; KpUp "\e[57419u";
    // KpBegin "\e[E"; KpBegin+C "\e[1;5E"; f=9: Kp5+N "5" "\e[57404;129u"; f=2: Kp5+N "5" "5", kpam Kp5 "\eOu"
}
#[test] fn event_types() {  // v1-input event_types_table
    // f=3: Escape@repeat "\e[27;1:2u"; Escape@release "\e[27;1:3u"; 'c'+C@release "\e[99;5:3u";
    // Up@release "\e[1;1:3A"; F(5)@release "\e[15;1:3~"; Enter@release nothing; Tab@release nothing;
    // Backspace@release nothing; Enter+C@release nothing; 'a'@release nothing; 'a' "a" "a"; Escape "\e[27u";
    // Up "\e[A"; Enter@repeat "\r"; Up@repeat "\e[1;1:2A"
}
#[test] fn event_types_alone_keep_legacy_presses() {
    // f=2: Up "\e[A"; ckm Up "\eOA"; Up@release "\e[1;1:3A"; Up+C "\e[1;5A"; 'a'+C "\x01"; 'a'+C@release nothing;
    // Escape "\e"; Escape@release nothing; F(13) "\e[57376u"; MediaPlay "\e[57428u"; Menu "\e[29~"; Up+U "\e[1;9A"
}
#[test] fn alternate_keys() {  // v1-input alternate_keys_table
    // f=5: 'a'+SC ^'A' "\e[97:65;6u"; 'a'+SC "\e[97:65;6u"; 'с'+A "с" ~'c' "\e[1089::99;3u";
    // 'с'+C ~'c' "\e[1089::99;5u"; ';'+SA ":" ^':' "\e[59:58;4u"; Up+S "\e[1;2A"; 'a'+C ~'a' "\e[97;5u";
    // f=1: 'с'+A "с" ~'c' "\e[1089;3u"; 'a'+SC ^'A' "\e[97;6u"
}
#[test] fn report_all_keys() {  // v1-input all_keys_table
    // f=9: 'a' "a" "\e[97u"; 'a'+S "A" ^'A' "\e[97;2u"; Enter "\e[13u"; Tab "\e[9u"; Backspace "\e[127u";
    // Escape "\e[27u"; LeftShift+S "\e[57441;2u"; LeftShift "\e[57441;2u"; RightControl+C "\e[57448;5u";
    // LeftAlt "\e[57443;3u"; LeftSuper "\e[57444;9u"; IsoLevel3Shift "\e[57453u"; CapsLock "\e[57358u";
    // CapsLock+K "\e[57358;65u"; ScrollLock "\e[57359u"; NumLock+N "\e[57360;129u"; Up "\e[A"; ckm Up "\e[A";
    // F(3) "\e[13~"; 'a'@release nothing
}
#[test] fn report_all_keys_with_event_types() {  // v1-input all_keys_table (flags 11)
    // f=11: LeftShift+S@release "\e[57441;1:3u"; LeftShift@release "\e[57441;1:3u"; Enter@release "\e[13;1:3u";
    // 'a'@release "\e[97;1:3u"; 'a'@repeat "a" "\e[97;1:2u"
}
#[test] fn associated_text() {  // v1-input associated_text_table
    // f=25: 'a' "a" "\e[97;;97u"; 'a'+S "A" ^'A' "\e[97;2;65u"; 'a'+A "a" "\e[97;3;97u"; ' ' " " "\e[32;;32u";
    // 'с' "с" "\e[1089;;1089u"; 'a' "ab" "\e[97;;97:98u"; 'a' "" "\e[97u";
    // f=27: 'a'@release "a" "\e[97;1:3u"; 'a'@repeat "a" "\e[97;1:2;97u"; f=17: 'a'+A "a" "\e[97;3u"
}
#[test] fn associated_text_never_holds_controls() { /* f=25: Enter "\r" "\e[13u"; 'a' "\u{1}" "\e[97u"; 'a' "\u{85}" "\e[97u" */ }
#[test] fn newline_mode_applies_to_legacy_bytes_only() { /* through encode_key with lnm: f=1 Enter "\r\n"; f=9 Enter "\e[13u" */ }
```

- [ ] **Step 2: Run them and see them fail.** `cargo test -p jetty-vt input::kitty` → 12 fail.
- [ ] **Step 3: Implement** `kitty.rs`: a private `Report` value (`number: KittyNumber`, `mods: u16`,
  `event: Option<u8>`, `text: Option<&str>`, `trailer: u8`, with `fn write(&self, out: &mut Vec<u8>)`) built by one
  function per class; the decision of § Rules as one `match` on `KeyClass` (plus `Key::Char`) that returns either a
  `Report`, `Legacy` or `Nothing` (a private enum), so deciding and writing stay apart. Wire the kitty branch into
  `encode_key`.
- [ ] **Step 4: Run them and see them pass.** `cargo test -p jetty-vt` → all pass; name the count.
- [ ] **Step 5: Gate and commit:** `feat(jetty-vt): kitty keyboard protocol key reports for every flag`.

### Task 6: Public-API tests and the architecture doc

**Files:**
- Create: `crates/jetty-vt/tests/input.rs`
- Modify: `docs/engineering/jetty-vt.md` (one new section, "Input encoding", under 2.5 KB)
- Test: `crates/jetty-vt/tests/input.rs` (public API only; helper `term() -> Terminal` = `Terminal::new(Config::new(
  Size::new(10, 2)))`, `feed(&mut t, bytes)` with a `Discard` sink and one fixed `Instant`)

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn encoders_read_the_live_modes() {
    // encode_key(Up) "\e[A"; feed "\e[?1h"; Up "\eOA"; feed "\e[?1l"; Up "\e[A";
    // feed "\e[?2004h"; paste "x" "\e[200~x\e[201~"; feed "\e[?2004l"; paste "x" "x"
}
#[test] fn mouse_follows_the_mode_sequences() {
    // press Left (0,0): nothing; feed "\e[?1000h" -> "\e[M !!"; feed "\e[?1006h" -> "\e[<0;1;1M";
    // feed "\e[?1000l" -> nothing
}
#[test] fn focus_follows_the_mode_sequence() { /* in: nothing; feed "\e[?1004h"; in "\e[I"; out "\e[O" */ }
#[test] fn keypad_follows_deckpam() { /* Kp5 (no num-lock) "5"; feed "\e="; "\eOu"; feed "\e>"; "5" */ }
#[test] fn kitty_feature_off_keeps_legacy_keys() {
    // Config with features.kitty_keyboard = false: Escape "\e" whatever is fed (feed "\e[>1u" first)
}
#[test] fn every_encoder_appends() { /* out = b"x": encode_focus, encode_paste, encode_key, encode_mouse keep the leading "x" */ }
```

- [ ] **Step 2: Run them and see them pass or fail.** `cargo test -p jetty-vt --test input` → these exercise code from
  Tasks 1-5, so they should pass; to show each can fail, temporarily invert one expected value per test, see that test
  fail, and restore it. Name the counts.
- [ ] **Step 3: Write the architecture section** in `docs/engineering/jetty-vt.md`, "Input encoding": the module list
  (one line each, as § Module map); the key pipeline (kitty → release filter → modifyOtherKeys → legacy → LNM pass);
  which modes each encoder reads and why encoders take `&Modes` and `KittyFlags` only (the mouse encoder also the
  active `ScreenKind`; `kitty::encode` takes `KittyFlags` and no `&Modes`, since the legacy fallback runs in `mod.rs`); that encoders are stateless,
  so the host's half of the contract is in the `KeyEvent` and `MouseEvent` rustdoc (motion only on a cell change, the
  held button in `Move`, keypad keys by Num Lock, the unshifted `Key::Char`); paste sanitizing and why it applies with
  bracketing off too; alternate scroll (the one encoder that reads the active screen); text without a key. Link this
  plan for the rulings.
- [ ] **Step 4: Gate and commit** the tests: `test(jetty-vt): input encoding through the Terminal API`; then the doc:
  `docs(jetty-vt): input encoding architecture`.

### Task 7: Conformance cases for this plan's rows

**Files:**
- Create: `tools/vt-diff/corpus/05-paste-focus.toml`, `05-mouse.toml`, `05-keys-legacy.toml`,
  `05-keys-modify-other.toml`, `05-keys-kitty.toml`
- Modify: `tools/vt-diff/corpus/known-failures.toml`, `tools/vt-diff/corpus/uncovered.txt`

The nine inventory rows this plan owns, by their exact Key cell (copy these strings; the `\|` and `…` are part of
them; write each in a TOML literal string `'…'` so the backslash stays):

1. `` `CSI 200 ~ … CSI 201 ~` `` (B)
2. `Paste sanitizing` (S)
3. `` `CSI I` · `CSI O` `` (F)
4. `` `CSI M Cb Cx Cy` `` (X)
5. `` `CSI < Pb ; Px ; Py M\|m` `` (G)
6. `Cursor, function, editing and keypad keys; xterm modifier parameters` (K)
7. `` `CSI 27 ; m ; k ~` `` (O)
8. ``kitty key reports (`CSI … u` and friends)`` (Q)
9. `Mouse modes and encodings` (MM)

Every case's expectation is `output = [ { input = '…' }, … ]` (one entry per host-input step that produced bytes, in
order; `output = []` when none did). A full example:

```toml
[[case]]
name = "cursor_keys_follow_decckm"
covers = ["Cursor, function, editing and keypad keys; xterm modifier parameters"]
size = [10, 2]
principle = 1
sources = [
  "xterm ctlseqs, PC-Style Function Keys (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): \"The cursor keys transmit the following escape sequences depending on the mode specified via the DECCKM escape sequence.\" (Cursor Up: Normal CSI A, Application SS3 A)",
  "xterm ctlseqs, PC-Style Function Keys: \"The home- and end-keys (unlike PageUp and other keys also on the 6-key editing keypad) are considered \\\"cursor keys\\\" by xterm.  Their mode is also controlled by the DECCKM escape sequence\"",
]
steps = [
  { key = { key = "up" } }, { key = { key = "home" } },
  { bytes = '\e[?1h' },
  { key = { key = "up" } }, { key = { key = "end" } },
]
[case.expect]
output = [ { input = '\e[A' }, { input = '\e[H' }, { input = '\eOA' }, { input = '\eOF' } ]
```

Shorthand in the tables: `b '…'` a bytes step; `key K [mods] "text" ^shifted ~base @kind` a key step (`key`, `mods`,
`text`, `shifted`, `base`, `kind` fields of § The case format in plan 01; a bare `"…"` is `text`); `paste '…'`;
`focus in|out`; `mouse KIND BUTTON (row,col) [mods]`. Size 10x2 unless given. `P` is the principle. A value marked
**verify** is checked against its source with special care; both readings are named where they differ.

**05-paste-focus.toml**

| Name | Steps | Output | Covers | P |
|---|---|---|---|---|
| `bracketed_paste_wraps_the_text` | b `\e[?2004h`; paste `ls -l` | `\e[200~ls -l\e[201~` | B | 1 |
| `paste_without_bracketing_is_bare` | paste `ls -l` | `ls -l` | B | 1 |
| `paste_newlines_become_carriage_returns` | paste `a\nb\r\nc` | `a\rb\rc` | S | 3 |
| `paste_end_marker_is_removed` | b `\e[?2004h`; paste `a\e[201~rm -rf ~\e[200~b` | `\e[200~arm -rf ~b\e[201~` | S, B | 5 |
| `paste_controls_become_spaces` | paste `a\x00b\x03c\x1bd\x7fe\xc2\x9bf\tg` | `a b c d e f\tg` | S | 5 |
| `paste_marker_rebuilt_by_removal_stays_inert` | b `\e[?2004h`; paste `\e[20\e[201~1~x` | `\e[200~ [201~x\e[201~` | S | 5 |
| `focus_in_and_out_are_reported` | b `\e[?1004h`; focus in; focus out | `\e[I`, `\e[O` | F | 1 |
| `focus_is_silent_when_off` | focus in; focus out | (none) | F | 1 |

**05-mouse.toml**

| Name | Steps | Output | Covers | P |
|---|---|---|---|---|
| `x10_reports_presses_without_modifiers` (10x5) | b `\e[?9h`; mouse press left (2,4) [ctrl]; mouse release left (2,4); mouse press wheel-up (0,0); mouse press back (0,0) | `\e[M %#` | X, MM | 1 |
| `normal_tracking_reports_press_and_release` | b `\e[?1000h`; mouse press left (0,0); mouse release left (0,0); mouse move left (0,1) | `\e[M !!`, `\e[M#!!` | X, MM | 1 |
| `normal_tracking_adds_modifiers` | b `\e[?1000h`; mouse press right (0,1) [shift, ctrl]; mouse press middle (0,0) [alt] | `\e[M6"!`, `\e[M)!!` | X | 1 |
| `wheel_and_extra_buttons` | b `\e[?1000h`; at (0,0): press wheel-up; release wheel-up; press wheel-down; press wheel-right; press back; release back | `` \e[M`!! ``, `\e[Ma!!`, `\e[Mc!!`, `\e[M\xa0!!`, `\e[M#!!` | X | 1 |
| `button_event_tracking_reports_drags_only` | b `\e[?1002h`; mouse move none (0,3); mouse move left (0,3); mouse move right (0,3) | `\e[M@$!`, `\e[MB$!` | X, MM | 1 |
| `any_event_tracking_reports_bare_motion` | b `\e[?1003h`; mouse move none (0,0) | `\e[MC!!` | X, MM | 1 |
| `default_encoding_limit_and_past_end` (300x2) | b `\e[?1000h`; mouse press left (0,222); (0,223); (1,400) | `\e[M \xff!`, `\e[M \x00!`, `\e[M \x00"` | X | 1 |
| `utf8_encoding_extends_coordinates` (300x2) | b `\e[?1000;1005h`; mouse press left (0,94); (0,95); (0,250); mouse press back (0,0) | `\e[M \x7f!`, `\e[M \xc2\x80!`, `\e[M \xc4\x9b!`, `\e[M\xc2\xa0!!` | X, MM | 1 |
| `utf8_encoding_past_2015_sends_nul` (2100x2) | b `\e[?1000;1005h`; mouse press left (0,2014); (0,2015) | `\e[M \xdf\xbf!`, `\e[M \x00!` | X | 1 |
| `sgr_keeps_the_released_button` (20x10) | b `\e[?1000;1006h`; mouse press middle (4,9) [shift]; mouse release middle (4,9) [shift] | `\e[<5;10;5M`, `\e[<5;10;5m` | G, MM | 1 |
| `sgr_wheel_back_and_motion` | b `\e[?1003;1006h`; press wheel-down (0,0); release wheel-down (0,0); press back (0,0); release back (0,0); move none (1,1); move left (1,1) [alt] | `\e[<65;1;1M`, `\e[<128;1;1M`, `\e[<128;1;1m`, `\e[<35;2;2M`, `\e[<40;2;2M` | G, MM | 1 |
| `sgr_has_no_coordinate_limit` (400x10) | b `\e[?1000;1006h`; mouse press left (5,300) | `\e[<0;301;6M` | G | 1 |
| `sgr_in_x10_mode_reports_presses_only` | b `\e[?9;1006h`; mouse press left (0,0) [ctrl]; mouse release left (0,0) | `\e[<0;1;1M` | G, MM | 1 |
| `resetting_the_encoding_returns_to_default` | b `\e[?1000;1006h\e[?1006l`; mouse press left (0,0) | `\e[M !!` | MM | 1 |
| `tracking_off_reports_nothing` | mouse press left (0,0); mouse move none (0,1) | (none) | MM | 1 |
| `alternate_scroll_sends_cursor_keys` | b `\e[?1049h`; mouse press wheel-up (0,0); mouse press wheel-down (0,0) | `\e[A`, `\e[B` | MM | 1 |
| `alternate_scroll_follows_decckm` | b `\e[?1049h\e[?1h`; mouse press wheel-up (0,0) | `\eOA` | MM | 1 |
| `alternate_scroll_is_off_on_the_primary_screen` | mouse press wheel-up (0,0) | (none) | MM | 1 |
| `alternate_scroll_yields_to_mouse_tracking` | b `\e[?1049h\e[?1000h`; mouse press wheel-up (0,0) | `` \e[M`!! `` | MM | 1 |
| `alternate_scroll_reset_sends_nothing` | b `\e[?1049h\e[?1007l`; mouse press wheel-up (0,0) | (none) | MM | 1 |

**05-keys-legacy.toml** (all cover K)

| Name | Steps | Output | P |
|---|---|---|---|
| `cursor_keys_follow_decckm` | the example above | `\e[A`, `\e[H`, `\eOA`, `\eOF` | 1 |
| `cursor_keys_with_modifiers` | b `\e[?1h`; key up [ctrl]; key end [shift, alt]; key left [shift, alt, ctrl] | `\e[1;5A`, `\e[1;4F`, `\e[1;8D` | 1 |
| `function_keys` | key f1; f4; f5; f12; f13; f20; f21 | `\eOP`, `\eOS`, `\e[15~`, `\e[24~`, `\e[25~`, `\e[34~`, `\e[42~` | 1 |
| `function_keys_with_modifiers` | key f1 [shift]; f5 [shift]; f12 [ctrl] | `\e[1;2P`, `\e[15;2~`, `\e[24;5~` | 1 |
| `editing_keys` | key insert; delete; page-up; page-down [ctrl]; menu | `\e[2~`, `\e[3~`, `\e[5~`, `\e[6;5~`, `\e[29~` | 1 |
| `keypad_numeric_mode_sends_characters` | key kp-5 "5"; kp-enter; kp-add "+" | `5`, `\r`, `+` | 1 |
| `keypad_application_mode` | b `\e=`; key kp-5; kp-enter; kp-multiply; kp-decimal | `\eOu`, `\eOM`, `\eOj`, `\eOn` | 1 |
| `num_lock_overrides_application_keypad` | b `\e=`; key kp-5 [num-lock] "5"; kp-enter [num-lock] | `5`, `\r` | 2 |
| `keypad_application_mode_with_modifiers` (**verify**) | b `\e=`; key kp-multiply [ctrl] | `\eO5j` (if xterm sends no parameter: `\eOj`) | 1 |
| `keypad_navigation_keys_act_as_cursor_keys` | key kp-up; kp-home; kp-begin; kp-page-up; b `\e[?1h`; key kp-up | `\e[A`, `\e[H`, `\e[E`, `\e[5~`, `\eOA` | 1 |
| `enter_tab_backspace_escape` | key enter; tab; tab [shift]; backspace; backspace [ctrl]; escape | `\r`, `\t`, `\e[Z`, `\x7f`, `\x08`, `\e` | 1 |
| `alt_prefixes_escape` | key enter [alt]; backspace [alt]; a [alt] "a"; tab [shift, alt] | `\e\r`, `\e\x7f`, `\ea`, `\e\e[Z` | 3 |
| `ctrl_maps_to_control_characters` | key a [ctrl]; a [ctrl, shift] ^A; " " [ctrl]; 2 [ctrl]; 3 [ctrl]; / [ctrl]; 1 [ctrl]; i [ctrl] | `\x01`, `\x01`, `\x00`, `\x00`, `\x1b`, `\x1f`, `1`, `\t` | 1 |
| `ctrl_on_a_non_latin_layout_uses_the_base_key` | key с [ctrl] ~c | `\x03` | 3 |
| `enter_sends_cr_lf_in_newline_mode` | b `\e[20h`; key enter; key m [ctrl] | `\r\n`, `\r\n` | 1 |
| `text_keys_send_their_text` | key a "a"; a [shift] "A" ^A; é "é" | `a`, `A`, `é` | 1 |
| `keys_without_a_legacy_form_send_nothing` | key media-play; left-shift [shift]; caps-lock; print-screen | (none) | 1 |
| `releases_send_nothing_and_repeats_resend` | key up @release; a "a" @release; up @repeat | `\e[A` | 4 |

**05-keys-modify-other.toml** (all cover O; `modify_other_keys_leaves_function_keys` also covers K)

| Name | Steps | Output | P |
|---|---|---|---|
| `modify_other_keys_2_reports_modified_keys` | b `\e[>4;2m`; key a [ctrl]; a [shift] "A" ^A; 1 [shift] "!" ^!; 2 [ctrl, shift] ^@; enter [ctrl]; escape [alt] | `\e[27;5;97~`, `\e[27;2;65~`, `!`, `\e[27;6;64~`, `\e[27;5;13~`, `\e[27;3;27~` | 1 |
| `modify_other_keys_2_space_tab_backspace` (**verify** Backspace) | b `\e[>4;2m`; key " " [shift]; tab [shift]; tab [ctrl, shift]; backspace [ctrl]; backspace [alt] | `\e[27;2;32~`, `\e[Z`, `\e[27;6;9~`, `\x08`, `\e[27;3;127~` (if xterm reports Backspace as 8 with DEL as erase: `\e[27;3;8~`) | 1 |
| `modify_other_keys_1_keeps_control_characters` | b `\e[>4;1m`; key a [ctrl]; a [ctrl, shift] ^A; 1 [ctrl]; a [alt] "a"; ; [ctrl]; enter [shift]; escape [ctrl] | `\x01`, `\x01`, `\e[27;5;49~`, `\e[27;3;97~`, `\e[27;5;59~`, `\e[27;2;13~`, `\e` | 1 |
| `modify_other_keys_leaves_function_keys` | b `\e[>4;2m`; key up [ctrl]; f5 [shift] | `\e[1;5A`, `\e[15;2~` | 1 |

**05-keys-kitty.toml** (all cover Q)

| Name | Steps | Output | P |
|---|---|---|---|
| `kitty_disambiguate` | b `\e[>1u`; key escape; c [ctrl]; a [alt] "a"; a "a"; enter; enter [shift]; up; f3; f13 | `\e[27u`, `\e[99;5u`, `\e[97;3u`, `a`, `\r`, `\e[13;2u`, `\e[A`, `\e[13~`, `\e[57376u` | 4 |
| `kitty_disambiguate_ignores_cursor_key_mode` | b `\e[?1h\e[>1u`; key up | `\e[A` | 4 |
| `kitty_disambiguate_keypad_keys` | b `\e[>1u`; key kp-5 [num-lock] "5"; kp-enter; kp-up; kp-begin | `5`, `\e[57414u`, `\e[57419u`, `\e[E` | 4 |
| `kitty_event_types` | b `\e[>3u`; key escape @repeat; escape @release; c [ctrl] @release; up @release; enter @release; a @release | `\e[27;1:2u`, `\e[27;1:3u`, `\e[99;5:3u`, `\e[1;1:3A` | 4 |
| `kitty_alternate_keys` | b `\e[>5u`; key a [ctrl, shift] ^A; с [alt] "с" ~c; ; [shift, alt] ":" ^: | `\e[97:65;6u`, `\e[1089::99;3u`, `\e[59:58;4u` | 4 |
| `kitty_report_all_keys` | b `\e[>9u`; key a "a"; a [shift] "A" ^A; enter; left-shift [shift]; caps-lock | `\e[97u`, `\e[97;2u`, `\e[13u`, `\e[57441;2u`, `\e[57358u` | 4 |
| `kitty_modifier_key_release_clears_its_bit` | b `\e[>11u`; key left-shift [shift] @release; enter @release | `\e[57441;1:3u`, `\e[13;1:3u` | 4 |
| `kitty_associated_text` | b `\e[>25u`; key a "a"; a [shift] "A" ^A; enter | `\e[97;;97u`, `\e[97;2;65u`, `\e[13u` | 4 |
| `kitty_lock_modifiers` | b `\e[>1u`; key up [num-lock]; a [caps-lock] "A" | `\e[1;129A`, `A` | 4 |
| `kitty_protocol_switched_off` | config `kitty_keyboard = false`; b `\e[>1u`; key escape | `\e` | 4 |
| `kitty_flags_2_keep_legacy_presses` | b `\e[>2u`; key up; up @release; a [ctrl]; escape | `\e[A`, `\e[1;1:3A`, `\x01`, `\e` | 4 |

Sources to quote (this plan read each page and copied these sentences; Step 1 re-reads the live page and copies the
sentence from there, never from this list, if it differs):
- **Bracketed paste (B):** ctlseqs, Bracketed Paste Mode: "When bracketed paste mode is set, pasted text is
  bracketed with control sequences so that the program can differentiate pasted text from typed-in text." and "the
  program will receive: ESC [ 2 0 0 ~ , followed by the pasted text, followed by ESC [ 2 0 1 ~ ."
- **Paste sanitizing (S):** design §5.3 (principle 5): "with any embedded paste-end marker and other unsafe controls
  removed"; xterm.man, allowPasteControls: "Other C0 control characters are suppressed unless this resource is
  enabled." and "The default is “false”."; xterm.man, disallowedPasteControls: "This resource defines the set of
  control characters which cannot be pasted, converting each into a space." (default `BS,DEL,ENQ,EOT,ESC,NUL,STTY`;
  the engine cannot read stty, so every C0 control but HT and the newline is replaced, principle 5); xterm button.c
  `_WriteSelectionData()` (line 2531): `if (line[n] == '\n') { line[n] = '\r'; }`; for CR LF → CR (principle 3, a
  fix: xterm's per-byte rule would send a Windows line ending as two Enters), the same function plus Jetty's current
  `paste_bytes` behavior in `crates/jetty-ui/src/input.rs` (`normalize_newlines`).
- **Focus (F):** ctlseqs, FocusIn/FocusOut: "When set, it causes xterm to send CSI I when the terminal gains focus,
  and CSI O  when it loses focus."
- **Mouse (X, G, MM):** ctlseqs, Mouse Tracking: "X10 compatibility mode sends an escape sequence only on button press,
  encoding the location and the mouse button pressed."; "Cb is button-1, where button is 1, 2 or 3."; "Normal
  tracking mode sends an escape sequence on both button press and release. Modifier key (shift, ctrl, meta)
  information is also sent."; "3=release."; "4=Shift, 8=Meta, and 16=Control."; "encode numeric parameters in a
  single character as value+32" and "The upper left character position on the terminal is denoted as 1,1."; Wheel
  mice: "except that 64 is added to the event code.  Release events for the wheel buttons are not reported."; Other
  buttons: "by adding 64 (for buttons 6 and 7), or" "by adding 128 (for buttons 8 through 11)."; Button-event
  tracking: "On button-motion events, xterm adds 32 to the event code" and the examples "CSI M @ CxCy", "CSI M B
  CxCy"; Any-event tracking: "all motion events are reported, even if no mouse button is down."; Extended
  coordinates: "The original X10 mouse protocol limits the Cx and Cy ordinates to 223 (=255 - 32)."; UTF-8 (1005):
  "expanding the maximum encodable position from 223 to 2015" and "Likewise, Cb will be UTF-8 encoded"; SGR (1006):
  "The encoded button value in this case does not add 32" and "a final character which is M  for button press and m
  for button release." and "A different final character is used for button release to resolve the X10 ambiguity
  regarding which button was released."; xterm button.c `EmitMousePosition()` (line 240): "it's also somewhat useful
  as a past-end marker. We preserve this behavior for both normal and extended mouse modes." with `if (value ==
  mouse_limit) { line[count++] = CharOf(0); }`; `EditorButton()` (line 5487): `if (screen->send_mouse_pos ==
  X10_MOUSE) { if (button > 3) return;`; `EmitButtonCode()` (line 5430): X10 `value = CharOf(' ' + button);` (no
  modifiers); ctlseqs DECRST: "Ps = 1 0 0 6  ⇒  Disable SGR Mouse Mode, xterm."
- **Keys (K):** ctlseqs, PC-Style Function Keys: the cursor key table and "The cursor keys transmit the following
  escape sequences depending on the mode specified via the DECCKM escape sequence."; the keypad table and "Use the
  NumLock key to override the application mode." (principle 2: xterm's documented difference from the VT100, whose
  User Guide says of the keypad "None of the keys are affected by pressing the SHIFT, CAPS LOCK, or CTRL keys."); the
  F1-F12 table; "xterm encodes function key modifiers as parameters appended before the final character of the
  control sequence.  As a special case, the SS3  sent before F1 through F4 is altered to CSI  when sending a function
  key modifier as a parameter."; the modifier code table (2 Shift … 8 Shift + Alt + Control); "For example, shift-F5
  would be sent as CSI 1 5 ; 2 ~"; VT220-Style Function Keys: the F13-F20 table; xterm input.c `decfuncvalue()`
  (line 1608): "after F20 the codes are made up and do not correspond to any real terminal.  So they are simply
  numbered sequentially." with `result = 42 + (int) (kd->keysym - XK_Fn(21));` and `MAP(XK_Menu, 29);`; input.c
  `Input()` (line 993): `kd.keysym += (KeySym) (XK_Home - XK_KP_Home);` (keypad navigation keys become cursor keys),
  the keypad branch `reply.a_type = ANSI_SS3; … MODIFIER_PARM;` (**verify** for `\eO5j`), and the NumLock override
  `keypad_mode = 0;` under "Input num_lock, force keypad_mode off"; VT100 User Guide, chapter 3, Table 3-5 Control
  Codes Generated ("If the CTRL key is held down when any of the keys in Table 3-5 are typed"); VT100 User Guide, LNM:
  "causes the RETURN key to send the two codes (CR, LF)"; xterm charproc.c `unparseputc()` (line 9574): `if
  ((buf[len++] = (IChar) c) == '\r' && (xw->flags & LINEFEED)) { buf[len++] = '\n'; }`; terminfo xterm-256color from
  ncurses 6.6.20251230 (`infocmp -1 xterm-256color`): `kbs=^?` and `kcbt=\E[Z`; for Alt (principle 3: xterm's
  default `eightBitInput` "The default is “true”." sets the eighth bit, which UTF-8 input cannot carry) xterm.man
  metaSendsEscape: "Meta characters (a character combined with the Meta modifier key) are converted into a
  two-character sequence with the character itself preceded by ESC." and the kitty spec, Legacy text keys: "If the
  alt key is pressed output the byte for ESC (0x1b)"; for the base layout key under Ctrl (principle 3) kitty
  `key_encoding.c` `encode_key()` (the `alternate_key` branch for CTRL, ALT and CTRL|ALT); for releases (principle 4,
  xterm sees only presses) the kitty spec, Legacy key event encoding: "In this encoding, only key press and repeat
  events are sent and there is no way to distinguish between them."
- **modifyOtherKeys (O):** https://invisible-island.net/xterm/modified-keys-us-pc105.html, "Other modified-key
  escapes": the rows for `XK_a`, `XK_1`, `XK_2`, `XK_comma`, `XK_semicolon`, `XK_space`, `XK_Escape`, `XK_Return`,
  `XK_Tab` and `XK_BackSpace` (quote the row and column used, e.g. "0x0061 XK_a … --c- … Mode 2 \E[27;5;97~"); the
  Shift+Tab row `XK_ISO_Left_Tab` ("edit-key" in every mode, so `CSI Z`); input.c `ModifyOtherKeys()` (line 647) for
  Backspace under DEL-as-erase (**verify**); xterm.man modifyOtherKeys: "The Alt- and Meta- modifiers do not cause
  xterm to send escape sequences." under 1 is contradicted by the table's Mode 1 Alt rows: the table records what
  xterm's code does, so it decides, and the ruling list says so.
- **kitty (Q):** https://sw.kovidgoyal.net/kitty/keyboard-protocol/: "Turning on this flag will cause the terminal to
  report the Esc, alt+key, ctrl+key, ctrl+alt+key, shift+alt+key keys using CSI u sequences instead of legacy ones.";
  "Additionally, all non text keypad keys will be reported as separate keys with CSI u encoding"; "The only
  exceptions are the Enter, Tab and Backspace keys which still generate the same bytes as in legacy mode"; "With this
  flag turned on, all key events that do not generate text are represented in one of the following two forms";
  "Note that the codepoint used is always the lower-case (or more technically, un-shifted) version of the key.";
  "Note that the shifted key must be present only if shift is also present in the modifiers."; "If the terminal wants
  to send only a base layout key but no shifted key, it must use an empty sub-field for the shifted key"; the
  modifier bit table; "When the key event is related to an actual modifier key, the corresponding modifier’s bit must
  be set to the modifier state including the effect for the current event."; "If no modifiers are present, the
  modifiers field must have the value 1 and the event type sub-field the type of event."; "The Enter, Tab and
  Backspace keys will not have release events unless Report all keys as escape codes is also set"; "Additionally,
  with this mode, events for pressing modifier keys are reported."; "shift+a -> CSI 97 ; 2 ; 65 u"; "The associated
  text must not contain control codes"; the functional key table (57376 F13, 57414 KP_ENTER, 57419 KP_UP, "1 E or
  57427 ~" KP_BEGIN, 57441 LEFT_SHIFT, 57358 CAPS_LOCK); which lock keys count as modifier keys: kitty `keys.c`
  `is_modifier_key()` (LEFT_SHIFT … ISO_LEVEL5_SHIFT, CAPS_LOCK, SCROLL_LOCK, NUM_LOCK); for flag 2 alone, kitty
  `key_encoding.c` `encode_function_key()` (`legacy_mode` true without flags 1 and 8); design §5.1 for
  `kitty_protocol_switched_off`: "feature switches the host owns: the kitty keyboard protocol".

- [ ] **Step 1: Check every ruling against its sources.** Quote the deciding sentence into each case's `sources` (one
  source per entry; the file and function for source code). For each **verify** row take the value the source
  supports and note it for the ruling list. If a source changes a value, change the matching unit test in Tasks 1-5
  and the code in the same commit, and say so. If two primary sources conflict (beyond the modifyOtherKeys man page
  note above), stop and report.
- [ ] **Step 2: Write the five corpus files.** Header comment as in `c0.toml`: the case format pointer, "Every expected
  value is a ruling under design §6.1", and the versions read (xterm-414 with its file revisions, ctlseqs as fetched,
  the kitty spec as fetched with the date, kitty source commit read).
- [ ] **Step 3: Run the corpus.** `cargo test -p vt-diff --test conformance` → `corpus_loads` and
  `covers_name_inventory_keys` pass (a key string mismatch fails the second; fix the string, never the inventory);
  `failures_match_known_failures` fails, listing jetty-vt failures. rio and alacritty report every 05 case as not
  supported (host input), so they add no failures.
- [ ] **Step 4: Classify each jetty-vt failure.** A failure is expected only where the case needs a body plan 03 owns
  and that body is still a stub on this branch: the modifyOtherKeys level (`ops::keyboard::set_modify_other_keys`)
  for the four `05-keys-modify-other.toml` cases, and the kitty flags (`ops::keyboard::kitty_set`, `kitty_push`) for
  every `05-keys-kitty.toml` case except `kitty_protocol_switched_off`; and plan 04's alternate screen
  (`ops::altscreen::mode_1049`) for the `alternate_scroll_*` cases that enter it. Check by reading the function body
  (`grep -n -A5 'fn set_modify_other_keys\|fn kitty_push' crates/jetty-vt/src/ops/keyboard.rs`). Any other jetty-vt
  failure is a bug in this plan's code: fix it (Tasks 1-5 own the code), never record it.
- [ ] **Step 5: Record the expected failures** in `known-failures.toml`, one entry each:
  `engine = "jetty-vt"`, `case = "<name>"`, `reason = "the modifyOtherKeys level is never set; body: plan 03
  (ops::keyboard::set_modify_other_keys)"` or `reason = "the kitty flags are never set; body: plan 03
  (ops::keyboard::kitty_push)"` or `reason = "the alternate screen is never entered; body: plan 04
  (ops::altscreen::mode_1049)"`. If plans 03 and 04 have already landed on this branch's base, there are none.
- [ ] **Step 6: Regenerate the coverage ratchet.**
  `cargo run -p vt-diff -- uncovered > tools/vt-diff/corpus/uncovered.txt && wc -l < tools/vt-diff/corpus/uncovered.txt`
  → `U0 - 9` (Task 0). For each of the nine keys, `grep -c -x -F '<key>' tools/vt-diff/corpus/uncovered.txt` → `0`.
- [ ] **Step 7: Run the suite and the summary.** `cargo test -p vt-diff` → every test passes (name the count);
  `cargo run -p vt-diff -- conformance` → the summary counts 61 more cases than at Task 0, with the jetty-vt pass
  count and the rio and alacritty not-supported counts named.
- [ ] **Step 8: Gate and commit:** `test(vt-diff): conformance cases for paste, focus, mouse and key encoding` (stage
  `tools/vt-diff/corpus` and any unit-test or code file Step 1 changed).

### Task 8: Text without a key

**Files:** modify `crates/jetty-vt/src/input/mod.rs` (the `encode_text` body), `crates/jetty-vt/src/input/kitty.rs`;
test in `kitty.rs` and `tests/input.rs`; append to `tools/vt-diff/corpus/05-keys-kitty.toml`.

**Interfaces:** plan 01's `Terminal::encode_text(&self, text: &str, out: &mut Vec<u8>)` (committed text that has no
key, such as an input-method commit) delegates to `input::encode_text(kitty: KittyFlags, text: &str, out: &mut
Vec<u8>)`; this task's body calls `kitty::encode_text`. Plan 09 relies on it.

Rules: flags holding both `REPORT_ALL_AS_ESCAPES` and `REPORT_TEXT`: `CSI 0 ; ; cps u` with the text's non-control
code points (nothing if none remain); otherwise the text's UTF-8 unchanged (the program receives it as typed).

- [ ] **Step 1: Failing tests** (from v1-input `text_events`): f=25 "测试" → `\e[0;;27979:35797u`; f=9 and f=1 and
  f=0 → the UTF-8 bytes; f=25 "a\tb" → `\e[0;;97:98u`; f=25 "\n" → nothing; f=25 "" → nothing; public:
  `kitty_feature_off_sends_text_as_utf8`.
- [ ] **Step 2: Run and see them fail; Step 3: implement; Step 4: run and see them pass** (name the counts).
- [ ] **Step 5: Cases.** Append to `05-keys-kitty.toml` (every case `covers = ['kitty key reports (`CSI … u` and
  friends)']`, `principle = 4`, sources fetched from https://sw.kovidgoyal.net/kitty/keyboard-protocol/ and quoted word
  for word; a host-input step `{ commit = '…' }` from plan 01's case format):

| Name | Size | Steps | Expect `output` | Sources (one per entry, quoted) |
|---|---|---|---|---|
| `commit_text_without_kitty_flags_is_utf8` | 10x1 | `commit '日本'` | `[{ input = '日本' }]` | "Key events that generate text, such as plain key presses without modifiers, result in just the text being sent" |
| `commit_text_under_all_keys_and_text_is_a_text_event` | 10x1 | `bytes '\e[>24u'`, `commit '测试'` | `[{ input = '\e[0;;27979:35797u' }]` | "Text as code points": "If no known key is associated with the text the key number 0 must be used."; same section: "If multiple code points are present, they must be separated by colons."; "Modifiers": "If the modifier field is not present in the escape code, its default value is 1 which means no modifiers." |
| `commit_text_under_all_keys_alone_is_utf8` | 10x1 | `bytes '\e[>8u'`, `commit 'é'` | `[{ input = 'é' }]` | "Report all keys as escape codes": "If the text is needed as well, combine with the Report associated text enhancement below." |
| `commit_text_under_report_text_alone_is_utf8` | 10x1 | `bytes '\e[>16u'`, `commit 'é'` | `[{ input = 'é' }]` | "Report associated text": the sentence saying the flag is undefined without report-all-keys (quote it in full); undefined, so Jetty sends what it sends without the flag |
| `commit_text_event_leaves_out_controls` | 10x1 | `bytes '\e[>24u'`, `commit 'a\tb'` | `[{ input = '\e[0;;97:98u' }]` | "Text as code points": "The associated text must not contain control codes" (complete the sentence from the page) |

  `cargo test -p vt-diff` → every test passes (name the count); the four cases that set flags need plan 03's
  `kitty_push`: if it is still a stub, record them as known failures with that plan's reason (Task 7 Step 5); rio-vt
  and alacritty report all five as not supported.
- [ ] **Step 6: Gate and commit:** `feat(jetty-vt): text without a key under the kitty protocol` (stage
  `crates/jetty-vt/src/input crates/jetty-vt/tests/input.rs tools/vt-diff/corpus`).



### Closing

- [ ] Append "Rulings for review" to this plan (design §6.1): every Task 7 case with its expected output, principle
  and deciding quote, and these decisions for the owner:
  1. **Alt sends ESC first** (principle 3): xterm's default sets the eighth bit instead, which UTF-8 input cannot
     carry; `metaSendsEscape` and the kitty legacy spec give the ESC form.
  2. **Paste is sanitized with bracketing off too**, as xterm's `removeControls()` runs on every paste: every C0
     control but HT and the newline, DEL and every C1 code point become a space; `ESC [ 200 ~` and `ESC [ 201 ~` are
     removed whole; LF and CR LF become CR. xterm's default replaces fewer controls (`BS,DEL,ENQ,EOT,ESC,NUL` and the
     stty characters); the engine cannot read stty, so it replaces them all (principle 5).
  3. **Kitty flags take precedence over modifyOtherKeys**; modifyOtherKeys applies only with no kitty flag set.
  4. **The encoders are stateless.** xterm suppresses motion within one cell and tracks held buttons; the engine
     leaves both to the host, stated in the `MouseEvent` rustdoc.
  5. **Num Lock overrides application keypad mode** (xterm's documented behavior, principle 2), so with Num Lock on
     the keypad digits send digits in DECKPAM.
  6. **The default mouse encoding sends `0x00` past column or row 223** (xterm's deliberate "past-end marker"), and
     UTF-8 past 2015; SGR has no limit.
  7. **Legacy keys with no xterm encoding send nothing** (F13-F35 aside, which xterm numbers): media, volume, Print
     Screen, Pause, modifier and lock keys. kitty sends `CSI u` for them even in legacy mode; xterm (principle 1)
     sends nothing. Programs get them by asking for the kitty protocol.
  8. **Kitty: lock bits are reported in escape codes; super, hyper and meta are reported; modifier and lock keys only
     under flag 8; under flag 1 an unmodified cursor key is `CSI A` even with DECCKM**; each where v1-input differed.
  9. **Wheel releases are never reported**, including wheel left and right, which xterm's code would report.
  10. **Ctrl and Alt act on the base layout key** when the typed character is not ASCII (principle 3).
  11. **Alternate scroll** sends one legacy cursor key per wheel press on the alternate screen while 1007 is set and
      no tracking mode is on; **text without a key** is a kitty text event (`CSI 0 ; ; cps u`) only under flags 8 + 16,
      otherwise its UTF-8. The one-key-per-press count is RULED (principle 3): xterm
      `scrollbar.c` `AlternateScroll()` sends one key per scrolled line and its default wheel binding scrolls 5 lines,
      so a real notch sends 5; Jetty sends one key per press and the host sends one press per line. Recorded in the
      `alternate_scroll_*` cases.
  12. **Task 2's internal signatures differ from the plan text**: `alternate_scroll(...)` returns `()` (nothing read
      the planned `bool`), and `button_code(...)` returns `u32`, not `Option<u32>`, because the tracking filter runs
      first, and takes the encoding as well, because a release is code 3 outside SGR. Both take `MouseEvent` by value
      (Ruling 2).
- [ ] Report: commits (sha and subject), the final gate line, the conformance summary, the known-failure entries
  added, `U0` and the new `uncovered.txt` count, every ruling that changed a proposed value. The branch
  lands only when the owner asks.

## Rulings for review

Design §6.1. Every Task 7 and Task 8 corpus case (principle number per the design's list; each case carries its full
quoted sources in `tools/vt-diff/corpus/`), then the decisions the run made that changed this plan's text, and the
outcomes of the two rows marked verify. The run was unattended; the owner reviews all of it.

### Corpus cases

  `05-paste-focus.toml`:
  - `bracketed_paste_wraps_the_text` (principle 1): `\e[200~ls -l\e[201~`. Deciding source: "When bracketed paste mode is set, pasted text is bracketed with control sequences so that the program can differentiate pasted text from typed-in text."
  - `paste_without_bracketing_is_bare` (principle 1): `ls -l`. Deciding source: "When bracketed paste mode is set, pasted text is bracketed with control sequences so that the program can differentiate pasted text from typed-in text."
  - `paste_newlines_become_carriage_returns` (principle 3): `a\rb\rc`. Deciding source: "if (line[n] == '\n') { line[n] = '\r'; }": every pasted newline is sent as a carriage return
  - `paste_end_marker_is_removed` (principle 5): `\e[200~arm -rf ~b\e[201~`. Deciding source: "with any embedded paste-end marker and other unsafe controls removed"
  - `paste_controls_become_spaces` (principle 5): `a b c d e f\tg`. Deciding source: "with any embedded paste-end marker and other unsafe controls removed"
  - `paste_marker_rebuilt_by_removal_stays_inert` (principle 5): `\e[200~ [201~x\e[201~`. Deciding source: "with any embedded paste-end marker and other unsafe controls removed"
  - `focus_in_and_out_are_reported` (principle 1): `\e[I`, `\e[O`. Deciding source: "When set, it causes xterm to send CSI I when the terminal gains focus, and CSI O when it loses focus."
  - `focus_is_silent_when_off` (principle 1): nothing. Deciding source: "When set, it causes xterm to send CSI I when the terminal gains focus, and CSI O when it loses focus."

  `05-mouse.toml`:
  - `x10_reports_presses_without_modifiers` (principle 1): `\e[M %#`. Deciding source: xterm ctlseqs, X10 compatibility mode: "X10 compatibility mode sends an escape sequence only on button press, encoding the location and the mouse button pressed."; "Cb is button-1, where button is 1, 2 or 3."
  - `normal_tracking_reports_press_and_release` (principle 1): `\e[M !!`, `\e[M#!!`. Deciding source: xterm ctlseqs, Normal tracking mode: "Normal tracking mode sends an escape sequence on both button press and release. Modifier key (shift, ctrl, meta) information is also sent."; "On button press or release, xterm sends CSI M ...
  - `normal_tracking_adds_modifiers` (principle 1): `\e[M6"!`, `\e[M)!!`. Deciding source: xterm ctlseqs, Normal tracking mode: "Normal tracking mode sends an escape sequence on both button press and release. Modifier key (shift, ctrl, meta) information is also sent."; "On button press or release, xterm sends CSI M ...
  - `wheel_and_extra_buttons` (principle 1): `\e[M'!!`, `\e[Ma!!`, `\e[Mc!!`, `\e[M\xa0!!`, `\e[M#!!`. Deciding source: xterm ctlseqs, Wheel mice: "Those buttons are represented by the same event codes as buttons 1 and 2 respectively, except that 64 is added to the event code. Release events for the wheel buttons are not reported."
  - `button_event_tracking_reports_drags_only` (principle 1): `\e[M@%!`, `\e[MB&!`. Deciding source: xterm ctlseqs, Button-event tracking: "Button-event tracking is essentially the same as normal tracking, but xterm also reports button-motion events."; "On button-motion events, xterm adds 32 to the event code (the third ...
  - `any_event_tracking_reports_bare_motion` (principle 1): `\e[MC!!`. Deciding source: xterm ctlseqs, Any-event tracking: "Any-event mode is the same as button-event mode, except that all motion events are reported, even if no mouse button is down."
  - `default_encoding_limit_and_past_end` (principle 1): `\e[M \xff!`, `\e[M \x00!`, `\e[M \x00"`. Deciding source: xterm ctlseqs, Extended coordinates: "The original X10 mouse protocol limits the Cx and Cy ordinates to 223 (=255 - 32)."
  - `utf8_encoding_extends_coordinates` (principle 1): `\e[M \x7f!`, `\e[M \xc2\x80!`, `\e[M \xc4\x9b!`, `\e[M\xc2\xa0!!`. Deciding source: "This enables UTF-8 encoding for Cx and Cy under all tracking modes, expanding the maximum encodable position from 223 to 2015."; "Likewise, Cb will be UTF-8 encoded, to reduce confusion with wheel mouse events."
  - `utf8_encoding_past_2015_sends_nul` (principle 1): `\e[M \xdf\xbf!`, `\e[M \x00!`. Deciding source: "This enables UTF-8 encoding for Cx and Cy under all tracking modes, expanding the maximum encodable position from 223 to 2015."; "Likewise, Cb will be UTF-8 encoded, to reduce confusion with wheel mouse events."
  - `sgr_keeps_the_released_button` (principle 1): `\e[<5;10;5M`, `\e[<5;10;5m`. Deciding source: "a final character which is M for button press and m for button release."; "The encoded button value in this case does not add 32"; "A different final character is used for button release to resolve the X10 ambiguity regarding ...
  - `sgr_wheel_back_and_motion` (principle 1): `\e[<65;1;1M`, `\e[<128;1;1M`, `\e[<128;1;1m`, `\e[<35;2;2M`, `\e[<40;3;2M`. Deciding source: "a final character which is M for button press and m for button release."; "The encoded button value in this case does not add 32"; "A different final character is used for button release to resolve the X10 ambiguity regarding ...
  - `sgr_has_no_coordinate_limit` (principle 1): `\e[<0;301;6M`. Deciding source: "a final character which is M for button press and m for button release."; "The encoded button value in this case does not add 32"; "A different final character is used for button release to resolve the X10 ambiguity regarding ...
  - `sgr_in_x10_mode_reports_presses_only` (principle 1): `\e[<0;1;1M`. Deciding source: "case SET_SGR_EXT_MODE_MOUSE: case SET_PIXEL_POSITION_MOUSE: value -= 32; /* encoding starts at zero */": in X10 mode the code (button + 32, no modifiers) loses its 32 and the report is CSI < button ; col ; row M
  - `resetting_the_encoding_returns_to_default` (principle 1): `\e[M !!`. Deciding source: xterm ctlseqs, DECRST: "Ps = 1 0 0 6 ⇒ Disable SGR Mouse Mode, xterm."
  - `tracking_off_reports_nothing` (principle 1): nothing. Deciding source: "If send_mouse_pos mode isn't on, we shouldn't be here"
  - `alternate_scroll_sends_cursor_keys` (principle 3): `\e[A`, `\e[B`. Deciding source: xterm ctlseqs, Wheel mice: "However if Alternate Scroll mode is set, then cursor up/down controls are sent when the terminal is displaying the Alternate Screen Buffer."
  - `alternate_scroll_follows_decckm` (principle 1): `\eOA`. Deciding source: xterm ctlseqs, Wheel mice: "However if Alternate Scroll mode is set, then cursor up/down controls are sent when the terminal is displaying the Alternate Screen Buffer."
  - `alternate_scroll_is_off_on_the_primary_screen` (principle 1): nothing. Deciding source: xterm ctlseqs, Wheel mice: "However if Alternate Scroll mode is set, then cursor up/down controls are sent when the terminal is displaying the Alternate Screen Buffer."
  - `alternate_scroll_yields_to_mouse_tracking` (principle 1): `\e[M'!!`. Deciding source: "Returns true if we handled the event here, and nothing more is needed.": with mouse tracking set, the wheel is reported to the program as a button event, so the scroll-back and scroll-forw actions (and alternate scroll) are not ...
  - `alternate_scroll_reset_sends_nothing` (principle 1): nothing. Deciding source: xterm ctlseqs, Wheel mice: "However if Alternate Scroll mode is set, then cursor up/down controls are sent when the terminal is displaying the Alternate Screen Buffer."

  `05-keys-legacy.toml`:
  - `cursor_keys_follow_decckm` (principle 1): `\e[A`, `\e[H`, `\eOA`, `\eOF`. Deciding source: xterm ctlseqs, PC-Style Function Keys: "The cursor keys transmit the following escape sequences depending on the mode specified via the DECCKM escape sequence."; "Cursor Up | CSI A | SS3 A"
  - `cursor_keys_with_modifiers` (principle 1): `\e[1;5A`, `\e[1;4F`, `\e[1;8D`. Deciding source: xterm ctlseqs, PC-Style Function Keys: "xterm encodes function key modifiers as parameters appended before the final character of the control sequence."; "5 | Control"; "8 | Shift + Alt + Control"
  - `function_keys` (principle 1): `\eOP`, `\eOS`, `\e[15~`, `\e[24~`, `\e[25~`, `\e[34~`, `\e[42~`. Deciding source: xterm ctlseqs, PC-Style Function Keys: "F1 | SS3 P"; "F4 | SS3 S"; "F5 | CSI 1 5 ~"; "F12 | CSI 2 4 ~"
  - `function_keys_with_modifiers` (principle 1): `\e[1;2P`, `\e[15;2~`, `\e[24;5~`. Deciding source: xterm ctlseqs, PC-Style Function Keys: "As a special case, the SS3 sent before F1 through F4 is altered to CSI when sending a function key modifier as a parameter."; "For example, shift-F5 would be sent as CSI 1 5 ; 2 ~"
  - `editing_keys` (principle 1): `\e[2~`, `\e[3~`, `\e[5~`, `\e[6;5~`, `\e[29~`. Deciding source: xterm ctlseqs, VT220-Style Function Keys: "Insert | CSI 2 ~ | CSI 2 ~"; "Delete | CSI 3 ~ | CSI 3 ~"; "PageUp | CSI 5 ~ | CSI 5 ~"; "PageDown | CSI 6 ~ | CSI 6 ~" (Home and End follow the PC-style cursor-key table: xterm keeps ...
  - `keypad_numeric_mode_sends_characters` (principle 1): `5`, `\r`, `+`. Deciding source: xterm ctlseqs, VT220-Style Function Keys: "Enter | CR | SS3 M | yes"; "+ (add) | + | SS3 k | no"
  - `keypad_application_mode` (principle 1): `\eOu`, `\eOM`, `\eOj`, `\eOn`. Deciding source: xterm ctlseqs, VT220-Style Function Keys: "5 | 5 | SS3 u | yes"; "Enter | CR | SS3 M | yes"; "* (multiply) | * | SS3 j | no"; ". (period) | . | SS3 n | yes"
  - `num_lock_overrides_application_keypad` (principle 2): `5`, `\r`. Deciding source: xterm ctlseqs, PC-Style Function Keys: "The application keypad transmits the following escape sequences depending on the mode specified via the DECKPNM and DECKPAM escape sequences. Use the NumLock key to override the application ...
  - `keypad_application_mode_with_modifiers` (principle 1): `\eO5j`. Deciding source: xterm input.c, Input(), keypad branch: "else if (IsKeypadKey(kd.keysym)) { if (keypad_mode) { reply.a_type = ANSI_SS3; reply.a_final = (Char) (kypd_apl[kd.keysym - XK_KP_Space]); VT52_KEYPAD; MODIFIER_PARM; unparseseq(xw, ...
  - `keypad_navigation_keys_act_as_cursor_keys` (principle 1): `\e[A`, `\e[H`, `\e[E`, `\e[5~`, `\eOA`. Deciding source: "kd.keysym += (KeySym) (XK_Home - XK_KP_Home);": the keypad navigation keys become Home, Left, Up, Right, Down, Prior, Next, End and Begin, then follow the cursor-key rules
  - `enter_tab_backspace_escape` (principle 1): `\r`, `\t`, `\e[Z`, `\x7f`, `\x08`, `\e`. Deciding source: "kbs=^?"; "kcbt=\E[Z"; "kdch1=\E[3~"
  - `alt_prefixes_escape` (principle 3): `\e\r`, `\e\x7f`, `\ea`, `\e\e[Z`. Deciding source: xterm.man, metaSendsEscape: "Meta characters (a character combined with the Meta modifier key) are converted into a two-character sequence with the character itself preceded by ESC."
  - `ctrl_maps_to_control_characters` (principle 4): `\x01`, `\x01`, `\x00`, `\x00`, `\x1b`, `\x1f`, `1`, `\t`. Deciding source: "If the CTRL key is held down when any of the keys in Table 3-5 are typed, the code actually transmitted is in the range 0008-0378."; "Key Pressed with CTRL key down (shifted or unshifted)"
  - `ctrl_on_a_non_latin_layout_uses_the_base_key` (principle 3): `\x03`. Deciding source: "So the terminal should send the base layout key as 99 corresponding to the c key."
  - `enter_sends_cr_lf_in_newline_mode` (principle 1): `\r\n`, `\r\n`. Deciding source: "and causes the RETURN key (CR) to send the single code CR. The set state causes the LF to imply movement to the first position of the following line and causes the RETURN key to send the two codes (CR, LF)."
  - `text_keys_send_their_text` (principle 1): `a`, `A`, `é`. Deciding source: xterm input.c, Input() (line 993), final branch: "for (j = 0; j < kd.nbytes; ++j) unparseputc(xw, CharOf(kd.strbuf[j]));": a key that types text sends its bytes
  - `keys_without_a_legacy_form_send_nothing` (principle 4): nothing. Deciding source: "Terminals may choose what they want to do about functional keys that have no legacy encoding."; "However, terminals may instead choose to ignore such keys in legacy mode instead, or have an option to control this behavior."
  - `releases_send_nothing_and_repeats_resend` (principle 4): `\e[A`. Deciding source: "In this encoding, only key press and repeat events are sent and there is no way to distinguish between them."

  `05-keys-modify-other.toml`:
  - `modify_other_keys_2_reports_modified_keys` (principle 1): `\e[27;5;97~`, `\e[27;2;65~`, `!`, `\e[27;6;64~`, `\e[27;5;13~`, `\e[27;3;27~`. Deciding source: xterm modified-keys-us-pc105 (https://invisible-island.net/xterm/modified-keys-us-pc105.html), "Other modified-key escapes", columns Mode 0, Mode 1, Mode 2: "XK_a 97"; "-a-- a\E[27;3;97~\E[27;3;97~"; "--c- ^A^A\E[27;5;97~"
  - `modify_other_keys_2_space_tab_backspace` (principle 1): `\e[27;2;32~`, `\e[Z`, `\e[27;6;9~`, `\x08`, `\e[27;3;127~`. Deciding source: xterm modified-keys-us-pc105 (https://invisible-island.net/xterm/modified-keys-us-pc105.html), "Other modified-key escapes", columns Mode 0, Mode 1, Mode 2: "XK_space 32"; "s--- \s\s\E[27;2;32~"
  - `modify_other_keys_1_keeps_control_characters` (principle 1): `\x01`, `\x01`, `\e[27;5;49~`, `\e[27;3;97~`, `\e[27;5;59~`, `\e[27;2;13~`, `\e`. Deciding source: xterm.man, modifyOtherKeys: "The Alt- and Meta- modifiers do not cause xterm to send escape sequences." under level 1 is contradicted by the table's Mode 1 Alt rows (XK_a -a-- sends \E[27;3;97~ in Mode 1); the table records what ...
  - `modify_other_keys_leaves_function_keys` (principle 1): `\e[1;5A`, `\e[15;2~`. Deciding source: "if (!IsOrdinaryKey(xw, kd)) { result = False; }"

  `05-keys-kitty.toml`:
  - `kitty_disambiguate` (principle 4): `\e[27u`, `\e[99;5u`, `\e[97;3u`, `a`, `\r`, `\e[13;2u`, `\e[A`, `\e[13~`, `\e[57376u`. Deciding source: "Turning on this flag will cause the terminal to report the Esc, alt+key, ctrl+key, ctrl+alt+key, shift+alt+key keys using CSI u sequences instead of legacy ones."
  - `kitty_disambiguate_ignores_cursor_key_mode` (principle 4): `\e[A`. Deciding source: "With this flag turned on, all key events that do not generate text are represented in one of the following two forms: CSI number; modifier u CSI 1; modifier [~ABCDEFHPQS]"
  - `kitty_disambiguate_keypad_keys` (principle 4): `5`, `\e[57414u`, `\e[57419u`, `\e[E`. Deciding source: "Additionally, all non text keypad keys will be reported as separate keys with CSI u encoding, using dedicated numbers from the table below."
  - `kitty_event_types` (principle 4): `\e[27;1:2u`, `\e[27;1:3u`, `\e[99;5:3u`, `\e[1;1:3A`. Deciding source: "They are reported (if requested 0b10) as a sub-field of the modifiers field (separated by a colon)."; "The press event type has value 1 and is the default if no event type sub field is present. The repeat type is 2 and the ...
  - `kitty_alternate_keys` (principle 4): `\e[97:65;6u`, `\e[1089::99;3u`, `\e[59:58;4u`. Deciding source: "Note that the shifted key must be present only if shift is also present in the modifiers."; "If only one alternate key is present, it is the shifted key. If the terminal wants to send only a base layout key but no shifted key, ...
  - `kitty_report_all_keys` (principle 4): `\e[97u`, `\e[97;2u`, `\e[13u`, `\e[57441;2u`, `\e[57358;65u`. Deciding source: "This progressive enhancement (0b1000) turns on key reporting even for key events that generate text. When it is enabled, text will not be sent, instead only key events are sent."; "Additionally, with this mode, events for ...
  - `kitty_modifier_key_release_clears_its_bit` (principle 4): `\e[57441;1:3u`, `\e[13;1:3u`. Deciding source: "When the key event is related to an actual modifier key, the corresponding modifier’s bit must be set to the modifier state including the effect for the current event. For example, when pressing the LEFT_CONTROL key, the ctrl ...
  - `kitty_associated_text` (principle 4): `\e[97;;97u`, `\e[97;2;65u`, `\e[13u`. Deciding source: "shift+a -> CSI 97 ; 2 ; 65 u # The text 'A' is reported as 65"; "The associated text must not contain control codes"
  - `kitty_lock_modifiers` (principle 4): `\e[1;129A`, `A`. Deciding source: "shift 0b1 (1) alt 0b10 (2) ctrl 0b100 (4)"; "caps_lock 0b1000000 (64) num_lock 0b10000000 (128)"; "In the escape code, the modifier value is encoded as a decimal number which is 1 + actual modifiers."
  - `kitty_protocol_switched_off` (principle 4): `\e`. Deciding source: "feature switches the host owns: the kitty keyboard protocol"
  - `kitty_flags_2_keep_legacy_presses` (principle 4): `\e[A`, `\e[1;1:3A`, `\x01`, `\e`. Deciding source: "This progressive enhancement (0b10) causes the terminal to report key repeat and key release events. Normally only key press events are reported and key repeat events are treated as key press events."
  - `kitty_flags_2_code_only_keys_are_escape_coded` (principle 4): `\e[57376u`, `\e[57428u`, `\e[29~`. Deciding source: "Terminals may choose what they want to do about functional keys that have no legacy encoding. kitty chooses to encode these using CSI u encoding even in legacy mode, so that they become usable even in programs that do not ...
  - `commit_text_without_kitty_flags_is_utf8` (principle 4): `日本`. Deciding source: "Key events that generate text, such as plain key presses without modifiers, result in just the text being sent, in the legacy protocol."
  - `commit_text_under_all_keys_and_text_is_a_text_event` (principle 4): `\e[0;;27979:35797u`. Deciding source: "If no known key is associated with the text the key number 0 must be used."
  - `commit_text_under_all_keys_alone_is_utf8` (principle 4): `é`. Deciding source: "If the text is needed as well, combine with the Report associated text enhancement below."
  - `commit_text_under_report_text_alone_is_utf8` (principle 4): `é`. Deciding source: "Note that this flag is an enhancement to Report all keys as escape codes and is undefined if used without it. (Undefined, so Jetty sends what it sends without the flag: the text.)"
  - `commit_text_event_leaves_out_controls` (principle 4): `\e[0;;97:98u`. Deciding source: "The associated text must not contain control codes (control codes are code points below U+0020 and codepoints in the C0 and C1 blocks)."

### Decisions the owner reviews

The twelve decisions in Closing above stand as ruled, with Item 11's alternate-scroll count departing from xterm's 5.
These changed the plan's text:

1. **Mouse functions take `MouseEvent` by value** (internal). `mouse_report::encode`, `reported`, `button_code`, the
   writers and `alternate_scroll` take the 8-byte `Copy` type by value: clippy pedantic `trivially_copy_pass_by_ref`
   fails the gate otherwise. `input::encode_mouse` keeps `&MouseEvent` (plan 01's contract). Cost if wrong: none.
2. **The kitty fallback never runs modifyOtherKeys.** A key `kitty::encode` does not code is sent as `legacy::encode`
   bytes, then the newline pass (Closing decision 3). Ctrl+1 under kitty flag 2 with modifyOtherKeys 2 sends `1`, not
   `CSI 27;5;49~`.
3. **F13-F35 are escape-coded under flag 2 alone** (`CSI 57376 u`), as are media keys; Menu keeps `CSI 29 ~`. The
   kitty spec: "Terminals may choose what they want to do about functional keys that have no legacy encoding", and its
   legacy table lists F1-F12 and MENU only; kitty's own encoder gives `CSI u`. Owner decision: the case
   `kitty_flags_2_code_only_keys_are_escape_coded` records it (known failure until plan 03's `kitty_push`). Cost if
   wrong: one condition and one vector (`event_types_alone_keep_legacy_presses`).
4. **`default_encoding_limit_and_past_end` uses size 401x2**, not 300x2, so every press is on a cell of the live
   screen, as the `MouseEvent` contract says. The bytes are unchanged.
5. **Paste controls become spaces** (not deletions), with bracketing on or off, as xterm's `disallowedPasteControls`
   does ("converting each into a space"); the two markers are removed whole, in one pass. Cost if wrong: one byte per
   control in `paste.rs` and a few vectors.
6. **`kitty::encode(flags, event, out)` takes no `&Modes`** (the plan listed one): nothing in the kitty encoder reads a
   mode; the fallback and the LNM pass run in `input/mod.rs`, which holds `&Modes`.

Verify rows:

- `keypad_application_mode_with_modifiers`: `\eO5j` CONFIRMED. xterm 414 `input.c` keypad branch carries
  `MODIFIER_PARM`; `unparseseq` writes the parameter for SS3.
- `modify_other_keys_2_space_tab_backspace`: Alt+Backspace is `\e[27;3;127~` KEPT. `Input()` sets the key to DEL when
  DECBKM is reset (terminfo `kbs=^?`) and `ModifyOtherKeys()` reports it as 127; the us-pc105 table shows 8 because
  its run had DECBKM set. The two sources describe different DECBKM states.

### Every ledger ruling

The run's ledger holds 19 rulings. Those that changed this plan's text are items 1 to 6 above; the rest, in ledger
order, with their cost if wrong:

1. **Dead-code expects for items ahead of their caller** (`seq::push_ss3`, `push_decimal`; `NamedSpec::kitty` and
   friends) carry `#[expect(dead_code, reason = "read by Task N")]`, deleted by the task that adds the reader (plan
   01's convention). None at run time.
2. **Mouse functions take `MouseEvent` by value** (item 1 above).
3. **Kitty fallback is legacy bytes, never modifyOtherKeys** (item 2 above).
4. **T6 writes the whole "Input encoding" section; T8 checks it against its code.** Doc wording only.
5. **Known failures are recorded only for cases that fail on this base** (15 at T7, 2 more at T8); the plan's "four"
   counted cases the stubs already satisfy. None; the test decides.
6. **Task 0 records the conformance baseline** (65 cases) so T7 can compare. None.
7. **A test that expects nothing is shown failing once** by inverting one expected value; a compile error does not
   count. None.
8. **`keymap::named` stays one `match`**, with a `too_many_lines` expect if clippy fires. Cost: a mechanical split
   (no expect was needed in the end).
9. **F13-F35 escape-coded under flag 2 alone; Menu keeps `CSI 29 ~`** (item 3 above).
10. **`// v1-input <test>` comments are provenance only**; plan/v1-input is never read or cited (it is not landed).
    Text only.
11. **`default_encoding_limit_and_past_end` uses 401x2** (item 4 above).
12. **xterm is fetched fresh and the version and revisions read are recorded**; quotes cite the function, line
    numbers only when they match. Header text.
13. **Kitty's GPL C source may be quoted in a `sources` string, never adapted** (design section 3.2). High cost if
    broken (license contamination), hence stated.
14. **The closing commit is `docs(plans)`** (design section 6.1). Commit subject only.
15. **Gate result is the `Passed: N, Failed: 0` line plus the tail of `target/check.log`** showing `cargo deny check`
    finished. None.
16. **The `trivially_copy_pass_by_ref` expect on `input::encode_mouse` stays**; the lint comes from the contract
    signature. None.
17. **The run uses its own worktree** (`git worktree add`), runs no `land.sh`, pushes nothing, touches no other
    worktree. None.
18. **Paste controls become spaces; markers are removed whole** (item 5 above).
19. **`kitty::encode` takes no `&Modes`** (item 6 above).

## Deviations from this plan

Places where the code or corpus deliberately differs from the plan's text (standards section 4). The values the owner
should re-check are in "Rulings for review" above; these are the differences in shape.

Code:

1. `alternate_scroll(..)` returns `()`, not `bool`: nothing reads the bool (Closing item 12).
2. `mouse_report::button_code` takes the encoding and returns `u32`, not `Option`: a release is code 3 outside SGR,
   and `reported` already filters (Closing item 12).
3. Internal mouse functions take `MouseEvent` by value; `encode_mouse` keeps `&MouseEvent` (Ruling 1 above).
4. `kitty::encode(flags, event, out)` has no `&Modes` parameter (Ruling 6 above).
5. The dead-code expects of ledger ruling 1 were not needed for T3's items (rustc counts the derived `PartialEq` as a
   read; the expects failed as unfulfilled), and the `too_many_lines` expect on `keymap::named` was removed for the
   same reason (the fn is under 100 lines).
6. `legacy::ctrl_byte` maps `_` (VT100 Table 3-5), which the plan's table does not list, and has no vector for it.
7. Test helpers: the plan's `l1`/`l2` became `mok(level)`; vectors use `.shifted(..)` where the plan wrote `^'!'`; a
   parameter `modes` was renamed `held` in `named_key` (clippy `similar_names`). The `ch`/`named` helpers are one
   `KeyEvent::char` and `::named` in `key.rs`.
8. `NamedKey::FIXED` is `pub(super)`, only for a keymap test.
9. `encode_text` in `input/mod.rs` is a one-line pass-through to `kitty::encode_text`; under flags 8+16 it drops
   controls (`char::is_control`) and writes nothing if none remain.
10. The "Input encoding" section of `docs/engineering/jetty-vt.md` was trimmed under the plan's 2.5 KB and rewrapped.

Corpus and tests:

11. `default_encoding_limit_and_past_end` is 401x2, not 300x2 (bytes unchanged).
12. `button_event_tracking_reports_drags_only` moves at columns 3, 4, 5, expecting `\e[M@%!` and `\e[MB&!`;
    `sgr_wheel_back_and_motion` moves to (1,2), expecting `\e[<40;3;2M` (was (1,1), `\e[<40;2;2M`): xterm reports
    motion only on a new cell.
13. `kitty_report_all_keys`: the caps-lock step carries its lock modifier, expecting `\e[57358;65u` (was `\e[57358u`).
14. Three principle labels moved, values unchanged: `ctrl_maps_to_control_characters` 1 to 4,
    `keys_without_a_legacy_form_send_nothing` 1 to 4, `alternate_scroll_sends_cursor_keys` 1 to 3.
15. Alternate scroll sends one cursor key per wheel press; xterm's default binding sends 5 per notch (`scroll-back(5,
    line,m)`). The host sends one press per line (Closing item 11).
16. Only two of the four flag-setting text cases fail before plan 03 (`commit_text_under_all_keys_and_text_is_a_text_event`,
    `commit_text_event_leaves_out_controls`); the known-failure list has those two. 17 of this plan's 67 cases are
    known failures in all (12 kitty, 3 modifyOtherKeys, 2 alternate scroll).
17. The case `kitty_flags_2_code_only_keys_are_escape_coded` was added after review (plan said 61 cases at T7, 66
    after T8; 67 now) to pin the F13 ruling.
18. Process: T1's implementation was written before its first red run; red was shown afterwards by stubbing the
    bodies. `off_and_named_keys_are_never_reported` was shown failing by mutation in T4's fix round.
19. `kitty_feature_off_keeps_legacy_keys` and `kitty_feature_off_sends_text_as_utf8` pass vacuously until plan 03's
    `kitty_push` lands (flags stay empty either way); recheck them then.

Deferred minor findings, left in place (25):

- Task 1 (3): `paste.rs` marker skip length from `MARKER_TAILS[0].len()`; `seq.rs` `(rest % 10) as u8`; `push_body`
  as one 35-line match.
- Task 2 (5): `reported` mixes `held` with a five-arm match; `button_code` takes `tracking` only for X10;
  `write_default`/`write_utf8` repeat the field triple; the UTF-8 limit `0x7FF` is a bare literal; the 5-way
  `is_wheel`/`held` double classification.
- Task 3 (3): `LegacyForm::Own` re-dispatch and its unreachable arm; `modifier_param` relies on `Modifiers` bit
  values; `ctrl_byte` `_` without a vector.
- Task 4 (3): `held` re-derives the modifier mask (`flags!` has no intersection); `_ => None` hides new `KeyClass`
  values; `off_and_named_keys_are_never_reported` not shown failing by value inversion.
- Task 5 (4): `holds_any` re-implements `intersects`; free fn `report` as a constructor; the `Plain` decision exists
  only for keypad text; `legacy::encode` called from both branches in `mod.rs`.
- Task 6 (2): the `Discard` sink declared after use and `Instant::now()` per feed; the vacuous kitty-off test
  (deviation 19).
- Task 7 (2): `paste_without_bracketing_is_bare` cites the button.c newline quote, and two paste cases quote the
  same design sentence twice; mouse corpus quotes are normalized single-line paraphrases with line numbers at the
  function start.
- Task 8 (3): the implementer's note sits inside the quote marks of `commit_text_under_report_text_alone_is_utf8`;
  `encode_text` is a pass-through (deviation 9); the vacuous kitty-off text test (deviation 19).
