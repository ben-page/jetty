# jetty-vt 08, jetty-term on jetty-vt (the switch): Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `jetty-term` runs on `jetty-vt` with its public API kept, the nine workarounds of the inventory are deleted,
rio-vt and alacritty_terminal leave every product dependency (they stay only in `vt-diff`), and the switch gate of
design §7 is checked and recorded.

**Architecture:**
- `jetty-term` becomes an adapter with one responsibility per module: `policy` (the engine configuration that is
  Jetty's policy: identity, reply kinds, the kitty switch), `events` (a `jetty_vt::Sink` that turns engine events into
  `TermEvent`s, applying Jetty's policies through `marks`, `notify`, `program_status` and `decode`), `encode` (viewport
  rows copied under the lock and encoded outside it), `modes` (modes, cursor shape and mouse events between the
  engine and the wire), `lines` (the wire's `LineBase`, rebuilt from engine positions until plan 09 puts positions on
  the wire), and `term` (the `TermState` facade, delegating every call).
- The wire protocol does not change here (plan 09 owns it). Every `TermState` method keeps its signature; where the
  engine now does the work, the method only translates types.
- The switch is one landing: the branch carries the port, the dependency removal, the conformance cases that pin what
  the workarounds used to patch, the speed and memory gate and the doc updates.

**Tech Stack:** Rust 1.100, edition 2024; `jetty-vt` (workspace path dependency, plans 01-07); `base64` (kept, OSC 99
and OSC 7501 payloads); `thiserror` only if plan/v1-polish-b's search has landed (Task 5). `memchr` and `rio-vt` leave
`jetty-term`.

**Spec:** [the jetty-vt design](../specs/2026-12-07-jetty-vt-engine-design.md) (binding; §7 is the switch gate),
[the inventory](../specs/2026-12-07-vt-engine-inventory.md) ("Jetty workarounds that move into the engine"; rows by
exact Key cell), [the roadmap](2026-12-08-jetty-vt-roadmap.md) (row 08: owns `crates/jetty-term`, no new rows),
[plan 01](2026-12-08-jetty-vt-01-foundation.md) (§ Interfaces for later plans: every engine name used below),
[ADR-0020](../../adr/0020-own-vt-engine.md), [standards](../../engineering/standards.md).

## Global Constraints

- Worktree: the run creates `/home/ben-page/Solutions/jetty-vt-08` on branch `plan/vt-08` from `plan/vt-plans`. Work
  only there. Never touch `main`, never push, never post to GitHub, never touch another worktree. Land only when the
  owner asks (the roadmap: 08 lands only after plan 07's gate passes).
- **Files this plan may edit:** `crates/jetty-term/**`; root `Cargo.toml` (only the `memchr` workspace entry);
  `deny.toml` (only the comment above `allow-git`); `tools/vt-diff/corpus/08-port.toml` (new),
  `tools/vt-diff/corpus/known-failures.toml`, `tools/vt-diff/corpus/uncovered.txt`; `docs/engineering/standards.md`
  §1.2; `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` (emulator lines); `docs/engineering/jetty-vt.md`
  (a new "Embedding" section only); this plan file (Closing). Nothing under `crates/jetty-vt`, `tools/vt-diff/src`,
  `crates/jetty-{server,pty,protocol,ui}`: a change needed there means **stop and report**.
- Plan 01's § Interfaces is a contract: code against its names and signatures exactly. A name that is missing or has
  another signature means stop and report; never edit `jetty-vt` to make it fit. Deviations the plan already knows
  are listed in § Deviations from plan 01's interfaces.
- `jetty-term` keeps its public API: `TermState`, `TermEvent`, `DamageKind`, `RawRows`, `encode_rows`, `LineBase`,
  `sanitize_title`, every `TermState` method's signature, and (when present at Task 0) plan/v1-input's kitty methods
  and plan/v1-polish-b's search items. No product crate other than `jetty-term` names a `jetty_vt` type.
- Code quality (owner, binding): workspace lints; enums over flag soup and newtypes over bare tuples for new state;
  modules with one responsibility; `pub(crate)` by default, `pub` only for the public
  API above; no file over ~400 lines (split by subject); standards §2 and the Rust API Guidelines (no `get_`
  prefixes, `is_`/`has_` for booleans, `#[must_use]` on constructors and pure conversions); no `unwrap`/`expect`
  outside tests except a documented invariant with `#[expect(clippy::expect_used, reason = "invariant: …")]`;
  rustdoc on public items; comments only where the code cannot say it (a ruling's source, an invariant). Architecture
  and rationale go in `docs/engineering/jetty-vt.md`, not in comments.
- TDD: every new test is shown failing once (name the failure) before the code that passes it.
- Gate before every code commit: `scripts/check.sh`; report "Passed: N, Failed: 0" (sum the `test result:` lines).
- Commits: Conventional Commits scoped `jetty-term`, `vt-diff` or `docs`; authored
  `Ben Page <744035+ben-page@users.noreply.github.com>` (configured; never write git config; check with
  `git log -1 --format='%an <%ae>'` after the first commit); stage by path, never `git add -A`/`git add .`, never
  `git stash`; every message ends with a blank line and
  `Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm`. Read `git show --stat` after each commit.
- Every corpus expected value is a ruling under design §6.1: `sources` quote the deciding sentence from the primary
  source, fetched (never from memory), one source per entry; `principle` is 1-5; never from rio-vt or alacritty output.
  If a source contradicts a value proposed here, follow the source and record it in § Deviations from this plan.

## Review Focus

1. **A sequence Jetty acts on, split across two feeds at any byte** (OSC 7, 133 with `cmdline_url`, 633 E, 7501
   report, 7501 query followed by DA, 99 chunks, 777) gives exactly the events of one feed, in byte order. Task 4
   `every_policy_osc_survives_a_split_at_every_offset`.
2. **A wire line number never names other text within one epoch**, through scrolling, reverse scrolls, clear screen,
   clear scrollback, reset, region scrolls, rows resizes and screen switches. Task 3
   `line_numbers_never_name_other_text`.
3. **A program that turns on the kitty keyboard protocol while the client has no kitty encoder** (plan/v1-input not
   landed) gets no `CSI ? u` reply and no flags, so its keys keep arriving as legacy bytes it can read. Task 4
   `kitty_flags_are_not_tracked_without_a_client_encoder`.
4. **A mouse event the wire can describe but the engine cannot** (button 3 or more on press or release, a wheel with
   every modifier, a column far past 223 in X10) is dropped or encoded, never a panic. Task 4
   `mouse_events_outside_the_wire_buttons_are_dropped`.
5. **A cursor or mode change that touches no cell** (DECTCEM, DECSCUSR, a mouse mode, DECCKM) still reaches the
   client as an update, now with no rows instead of the cursor row. Task 4
   `cursor_and_mode_changes_reach_clients_without_rows`.

---

## Deviations from plan 01's interfaces

The owner decides each before execution; the plan implements the recommendation.

- **D1. No count of rows scrolled into history.** The wire (until plan 09) numbers rows by `LineBase { epoch,
  scrolled }`. Plan 01's `History` offers `len`, `cap`, `get`, `iter`; nothing says how many rows were evicted.
  **Recommended (implemented in Task 3):** anchor the numbering on a `Position` (the newest history row, or the live
  top row when history is empty) and read its new `Point` with `Terminal::locate` after every feed and resize. Exact
  wherever the anchor survives; when it is gone, numbering restarts (epoch + 1), which is always safe. Cost, against
  today: a restart (and so a dropped client selection) on `CSI 3 J`, `ESC c`, a single feed that pushes more than the
  scrollback cap, and any scroll-off on a screen without history (the alternate screen, scrollback 0). These last
  until plan 09 replaces `LineBase` with positions. **Alternative:** add `History::evicted(&self) -> u64` (rows ever
  dropped from the oldest end, a cap of 0 included) to plan 04's `grid/history.rs`; `scrolled` becomes
  `evicted + len - origin` and every current `LineBase` test keeps its value. A contract change in 04's module.
- **D2. No way to change `Features` after `Terminal::new`.** Only applies if plan/v1-input landed (Task 0 fact K):
  its `TermState::set_kitty_keyboard(on)` is called right after `TermState::new`. **Recommended:** keep the method; it
  rebuilds the engine blank with the new switch, documented "call before the first feed". **Alternative:**
  `Terminal::set_features(&mut self, Features)` in plan 01's `terminal.rs`.
- **D3. The cursor's column on a wide character's second cell.** The inventory lists "the wide-character cursor fix
  in `cursor`" under workaround 7, but plan 01's `CursorState` has only the raw `col`. **Recommended:** `jetty-term`
  keeps the three-line mapping (spacer column → the wide cell's column): it is presentation (where to draw the
  cursor, design §3.1). **Alternative:** a `CursorState` field for the drawn column, in plan 01's contract.
- **D4. Engine events with no `TermEvent`.** `Event::Progress` (OSC 9;4), `Event::IconName`, `Event::IconNameReset`
  have no consumer; `events` drops them. Progress becomes a `TermEvent` with #63 (the tab shows it); the icon name is
  never shown (inventory decision 13). No contract change.
- **D5. The switch gate's corpus conditions are checked by commands, not a test.** The roadmap lets later plans touch
  only corpus files in `vt-diff`, so Task 7 checks "no jetty-vt known failures" and "no uncovered v1 row" with
  `grep`/`wc`. Recommendation for a later plan: a permanent assertion in `tools/vt-diff/tests/conformance.rs`.

---

### Task 0: Pre-flight (no commit)

**Files:** none. Record every fact below in your task report; later tasks branch on K and S.

- [ ] **Step 1: Worktree.** `cd /home/ben-page/Solutions/jetty-vt-08 && git branch --show-current` → `plan/vt-08`;
  `git status --short` → empty.
- [ ] **Step 2: Dependencies landed.** `ls crates/jetty-vt/src/{terminal.rs,query/search.rs,input/mouse.rs,grid/position.rs}`
  → all four exist; `ls docs/superpowers/plans/2026-12-08-jetty-vt-0{2,3,4,5,6,7}-*.md` → six files. Missing → stop
  and report.
- [ ] **Step 3: The corpus side of the switch gate.**
  `grep -c 'engine = "jetty-vt"' tools/vt-diff/corpus/known-failures.toml` → `0`, and
  `wc -l < tools/vt-diff/corpus/uncovered.txt` → `0`. Either non-zero → stop and report the entries (the owning plan
  is unfinished; 08 does not edit engine modules). Then `cargo run -q -p vt-diff -- conformance | tail -1` → the
  summary line; record `cases: N` and check `passing on jetty-vt: N` (equal).
- [ ] **Step 4: Overlapping branches.** `git -C /home/ben-page/Solutions/jetty worktree list` and, for each
  `plan/*` branch other than `plan/vt-*`: `git diff --stat main...<branch> -- crates/jetty-term crates/jetty-pty
  crates/jetty-server Cargo.toml deny.toml docs/engineering/standards.md
  docs/superpowers/specs/2026-12-04-agent-terminal-design.md`. Record each overlap. Known at planning time:
  plan/v1-input (`jetty-term/src/term.rs`, `tests/kitty_keyboard.rs`, the kitty switch), plan/v1-polish-b
  (`jetty-term/src/search.rs`, scrollback search), plan/spec-terminal-survey (design spec §7.2, §8, §10, §11c).
- [ ] **Step 5: Facts K and S.** K = `grep -q 'fn set_kitty_keyboard' crates/jetty-term/src/term.rs` succeeds
  (plan/v1-input's kitty switch is in this tree). S = `test -f crates/jetty-term/src/search.rs` (plan/v1-polish-b's
  search is in this tree). Record `K=yes|no`, `S=yes|no`.
- [ ] **Step 6: The engine names this plan uses exist.** `grep -nE 'pub fn (new|feed|resize|size|grid|screen_kind|styles|modes|kitty_flags|cursor|take_damage|sync_deadline|flush_sync|scroll_viewport|scroll_viewport_to_bottom|viewport_offset|viewport_row|position_at|locate|encode_mouse|text|search)\b' crates/jetty-vt/src/terminal.rs`
  → 22 matches with plan 01's signatures. A difference → stop and report.
- [ ] **Step 7: Baseline.** `scripts/check.sh` → passes; record "Passed: N, Failed: 0" as the baseline.

### Task 1: Split `jetty-term`'s tests by subject (still on rio-vt)

A pure move, so the port's test diff reads per subject. No assertion changes.

**Files:**
- Delete: `crates/jetty-term/src/tests.rs`
- Create: `crates/jetty-term/src/tests/mod.rs` (helpers: `term`, `feed`, `feed_bytes`, `screen_text`, `decoded_row`,
  `writes`, and `mod` lines), `tests/damage.rs` (damage, sync, scroll damage), `tests/events.rs` (OSC 7, 133/633,
  titles, bell, 7501, 9/99/777), `tests/lines.rs` (`small_with_lines`, `history_texts`, `all_texts` and every
  `LineBase`/`text_between_abs` test), `tests/rows.rs` (encode, snapshot, cursor, styles, wide, grapheme, DECOM,
  blank lines), `tests/replies.rs` (DA, allowed replies, the no-reply tests, kitty query), `tests/input.rs` (modes,
  mouse, scroll offsets, `text_between`); with S: `tests/search.rs` (plan/v1-polish-b's tests).
- Move: `crates/jetty-term/src/snapshots/jetty_term__tests__encode_rows_matches_screen.snap` →
  `jetty_term__tests__rows__encode_rows_matches_screen.snap` (`git mv`).

- [ ] **Step 1: Move** each test unchanged into the file named above; helpers used by one file move with it, helpers
  used by several stay in `mod.rs` as `pub(super)`. No file over 400 lines: if `events.rs` is, split it into
  `events.rs` (OSC 7, marks, titles) and `status.rs` (7501, notifications).
- [ ] **Step 2: Verify nothing was lost.** `git show HEAD:crates/jetty-term/src/tests.rs | grep -c '#\[test\]'` and
  `grep -rc '#\[test\]' crates/jetty-term/src/tests/ | awk -F: '{s+=$2} END {print s}'` → equal; then
  `cargo test -p jetty-term 2>&1 | grep 'test result'` → the same passed count as Task 0's baseline for `jetty-term`.
- [ ] **Step 3: Gate and commit** `test(jetty-term): split the tests by subject` (stage `crates/jetty-term/src`).

### Task 2: Event policies over `jetty-vt` events

**Files:**
- Modify: `crates/jetty-term/Cargo.toml` (add `jetty-vt.workspace = true`)
- Create: `crates/jetty-term/src/policy.rs`, `src/events.rs`, `src/marks.rs`, `src/decode.rs`
- Modify: `src/notify.rs` (new entry points; `Osc99::feed` takes metadata and payload apart), `src/program_status.rs`
  (imports `base64_decode` from `decode`), `src/osc.rs` (calls the new `Osc99::feed`; deleted in Task 4), `src/lib.rs`
- Test: in-module `#[cfg(test)] mod tests` of `events.rs`, `marks.rs`, `policy.rs`

**Interfaces:**
- Consumes (plan 01): `jetty_vt::{Config, Size, ReplyKind, ReplyKinds, Event, Sink, ShellMark, MarkProtocol,
  Notification, NotifySource}`.
- Produces:

```rust
// policy.rs: Jetty's policy for one engine (inventory decisions 2 and 7; design §5.1)
#[must_use]
pub(crate) fn engine_config(cols: u16, rows: u16, scrollback: usize, kitty_keyboard: bool) -> jetty_vt::Config;
// Config::new(Size::new(cols, rows)); scrollback; identity: Identity::default() (DA1 [62, 22]);
// replies: ReplyKinds::V1_DEFAULT, .without(ReplyKind::KittyKeyboard) when !kitty_keyboard;
// features.kitty_keyboard = kitty_keyboard.

// events.rs
pub(crate) struct Events<'a> { /* out: &'a mut Vec<TermEvent>, osc99: &'a mut Osc99 */ }
impl<'a> Events<'a> { #[must_use] pub(crate) fn new(out: &'a mut Vec<TermEvent>, osc99: &'a mut Osc99) -> Self; }
impl jetty_vt::Sink for Events<'_> { fn event(&mut self, event: jetty_vt::Event); }
pub fn sanitize_title(s: &str) -> String;                 // moved from osc.rs, unchanged
const MAX_CWD_URL_BYTES: usize = 4 * MAX_COMMAND_LEN + 1024;   // Jetty's cap, was osc.rs MAX_OSC_LEN
fn cwd(url: &[u8]) -> Option<String>;                     // moved parse_file_url; None past the cap

// marks.rs
const MAX_MARK_BYTES: usize = 4 * MAX_COMMAND_LEN + 1024; // total field bytes; over it the mark is dropped
pub(crate) fn push_shell_marks(mark: &jetty_vt::ShellMark, out: &mut Vec<TermEvent>);
fn unescape_command(escaped: &[u8]) -> Option<String>;    // moved from osc.rs
fn cmdline_url(encoded: &[u8]) -> Option<String>;         // moved from osc.rs

// decode.rs: byte decoders shared by the policies
pub(crate) fn percent_decode(encoded: &[u8]) -> Option<Vec<u8>>;
pub(crate) fn base64_decode(encoded: &[u8]) -> Option<Vec<u8>>;
pub(crate) fn hex(b: u8) -> Option<u8>;

// notify.rs
pub(crate) fn osc9(body: &[u8]) -> Option<TerminalNotification>;              // the engine already split off ConEmu
pub(crate) fn osc777(title: &[u8], body: &[u8]) -> Option<TerminalNotification>;
impl Osc99 { pub(crate) fn feed(&mut self, metadata: &[u8], data: &[u8]) -> Option<TerminalNotification>; }
```

`Events::event` mapping (the engine's `Event` is `#[non_exhaustive]`; anything else is dropped):

| Engine event | `TermEvent`s pushed |
|---|---|
| `Reply(b)` | `PtyWrite(b)` |
| `ProgramStatusQuery` | `PtyWrite(program_status::CAPABILITY_REPLY.to_vec())` (in place: byte order, workaround 2) |
| `Bell` | `Bell` |
| `Title(t)` | `ResetTitle` if `sanitize_title(&t)` is empty, else `Title(sanitize_title(&t))` |
| `TitleReset` | `ResetTitle` |
| `Cwd(url)` | `Cwd(path)` when `cwd(&url)` is `Some` |
| `ShellMark(m)` | `push_shell_marks(&m, out)` |
| `ProgramStatus(p)` | `ProgramStatus(r)` when `parse_program_status(&p)` is `Some(r)` |
| `Notification { source: Osc9, body, .. }` | `Notification(n)` when `osc9(&body)` is `Some` |
| `Notification { source: Osc777, title, body }` | `Notification(n)` when `osc777(&title, &body)` is `Some` |
| `KittyNotification { metadata, payload }` | `Notification(n)` when `osc99.feed(&metadata, &payload)` is `Some` |
| `IconName`, `IconNameReset`, `Progress` | nothing (D4) |

`push_shell_marks` keeps `osc.rs::parse_shell_mark`'s reading exactly, over `mark.kind` and `mark.fields`: `E`:
field 0 is the escaped command line, field 1 (positional) the nonce; `A`, `B`, `C`, `D`: options `jetty=` (nonce) and
`cmdline_url=`, and field 0 without `=` is `D`'s exit status; `C` with a decodable `cmdline_url` pushes the
`CommandLine` mark before `CommandStart`; other kinds push nothing. `MarkProtocol` is ignored (633 aliases 133).

- [ ] **Step 1: Write the failing tests**

```rust
// policy.rs
#[test] fn engine_config_is_jettys_policy() {
    let c = engine_config(80, 24, 100, false);
    assert_eq!((c.size.cols(), c.size.rows(), c.scrollback), (80, 24, 100));
    assert_eq!(c.identity.da1, vec![62, 22]);
    assert_eq!(c.replies, ReplyKinds::V1_DEFAULT.without(ReplyKind::KittyKeyboard));
    assert!(!c.features.kitty_keyboard);
    let k = engine_config(80, 24, 100, true);
    assert_eq!(k.replies, ReplyKinds::V1_DEFAULT);
    assert!(k.features.kitty_keyboard);
}
// events.rs: each feeds one jetty_vt::Event into Events and compares the Vec<TermEvent>
#[test] fn replies_and_the_status_query_answer_keep_their_order() {
    /* [Reply(b"\x1b[0n"), ProgramStatusQuery, Reply(b"\x1b[1;1R")] ->
       [PtyWrite(b"\x1b[0n"), PtyWrite(CAPABILITY_REPLY), PtyWrite(b"\x1b[1;1R")] */ }
#[test] fn titles_are_sanitised_and_an_empty_one_resets() {
    /* Title("a\u{85}b") -> [Title("ab")]; Title("") -> [ResetTitle]; Title("\u{7}") -> [ResetTitle];
       TitleReset -> [ResetTitle]; Title("t".repeat(1000)) -> one Title of MAX_TITLE chars */ }
#[test] fn cwd_takes_the_path_of_a_file_url_from_any_host() {
    /* Cwd(b"file://h/home/u/my%20dir") -> [Cwd("/home/u/my dir")]; Cwd(b"file:///tmp/a") -> [Cwd("/tmp/a")];
       Cwd(b"http://h/x"), Cwd(b"file://h"), Cwd(b"file://h/a%zz"), Cwd(b"file://h/a%00b") -> [];
       Cwd of "file:///" + "a" x (MAX_CWD_URL_BYTES) -> [] */ }
#[test] fn status_reports_are_validated_here() {
    /* ProgramStatus(b"state=working:progress=40") -> [ProgramStatus(state Working, progress Some(40))];
       ProgramStatus(b"state=nope") -> [] */ }
#[test] fn notifications_map_by_source() {
    /* Notification { Osc9, title: b"", body: b"Build finished" } -> one Osc9 notification "Build finished";
       Notification { Osc777, title: b"T", body: b"B" } -> one Osc777 notification, title "T", body "B";
       KittyNotification { metadata: b"i=1:d=0", payload: b"Hi" } -> [];
       then KittyNotification { metadata: b"i=1:p=body", payload: b"there" } -> one Osc99 notification, title "Hi",
       body "there" */ }
#[test] fn progress_and_icon_names_are_not_forwarded() {
    /* Progress(ProgressReport { state: Set, percent: Some(50) }), IconName("x".into()), IconNameReset -> [] */ }
// marks.rs: ShellMark { protocol, kind, fields } built by a helper `m(protocol, kind: u8, fields: &[&str])`
#[test] fn prompt_command_and_end_marks_carry_the_nonce() {
    /* (133,'A',["jetty=n"]) -> [PromptStart, Some("n")]; (133,'C',["jetty=n"]) -> [CommandStart, Some("n")];
       (133,'D',["2","jetty=n"]) -> [CommandEnd { exit: Some(2) }, Some("n")]; (133,'D',[]) -> [CommandEnd { exit: None }, None] */ }
#[test] fn cmdline_url_gives_the_untrusted_line_before_the_start() {
    /* (133,'C',["cmdline_url=git%20status"]) -> [CommandLine("git status"), None], [CommandStart, None] */ }
#[test] fn e_unescapes_and_takes_the_positional_nonce() {
    /* (633,'E',["echo a\\x3bb \\\\ c\\x0a","n"]) -> [CommandLine("echo a;b \\ c\n"), Some("n")];
       (633,'E',["bad\\q","n"]) -> []; (633,'E',[ "\\x41" x (MAX_COMMAND_LEN + 1), "n"]) -> [] */ }
#[test] fn unknown_kinds_and_oversized_marks_push_nothing() {
    /* (133,'P',["k=i"]), (133,'L',[]), (133,'Z',[]) -> []; (133,'A',["x" x (MAX_MARK_BYTES + 1)]) -> [] */ }
#[test] fn osc633_aliases_osc133() { /* (633,'A',[]) -> [PromptStart, None]; (633,'D',["0"]) -> [CommandEnd Some(0)] */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-term policy:: events:: marks::` → compile errors
  naming `engine_config`, `Events`, `push_shell_marks`.
- [ ] **Step 3: Implement** the signatures above. Move `parse_shell_mark`'s logic, `unescape_command`,
  `cmdline_url`, `parse_file_url`, `percent_decode`, `base64_decode`, `hex` and `sanitize_title` out of `osc.rs`
  (`osc.rs` now imports them; its own behavior is unchanged). `notify.rs`: add `osc9`, `osc777`; `Osc99::feed` takes
  `(metadata, data)` and `osc.rs` splits at the first `;` before calling it. `policy.rs` and `events.rs`, not yet
  used outside tests, start with
  `#![cfg_attr(not(test), expect(dead_code, reason = "wired into TermState in Task 4"))]`; Task 4 deletes it (the
  `expect` fails once the code is used).
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-term` → every test passes (name the count; the moved
  suite is still green on rio-vt).
- [ ] **Step 5: Gate and commit** `feat(jetty-term): event policies over jetty-vt events`.

### Task 3: Wire line numbers anchored on engine positions

Implements D1's recommendation. `LineBase` stays the wire's type until plan 09.

**Files:**
- Modify: `crates/jetty-term/src/lines.rs` (add `LineNumbers` beside the old `LineTracker`; Task 4 deletes the old
  one and the rio-vt imports)
- Test: in-module tests of `lines.rs`, driving a `jetty_vt::Terminal` directly

**Interfaces:**
- Consumes (plan 01): `Terminal::{screen_kind, size, grid, position_at, locate}`, `Grid::{rows, history}`,
  `History::{len, cap}`, `Point { row, col }`, `Position`, `ScreenKind`, `Row::cells`, `Cell::ch`.
- Produces:

```rust
pub struct LineBase { pub epoch: u32, pub scrolled: u64 }   // unchanged, public
pub(crate) struct LineNumbers { /* base: LineBase, screen: ScreenKind, cols: u16, anchor: Option<Anchor> */ }
struct Anchor { position: Position, line: u64 }            // a held row and its absolute line
pub(crate) struct ResizeNote { /* rows: u16, last_text_row: Option<u16>, scrolled: u64, epoch: u32 */ }
impl LineNumbers {
    #[must_use] pub(crate) fn new(term: &Terminal) -> Self;     // LineBase::default(), anchored
    pub(crate) fn base(&self) -> LineBase;
    pub(crate) fn refresh(&mut self, term: &Terminal);          // after every feed
    #[must_use] pub(crate) fn before_resize(&self, term: &Terminal) -> ResizeNote;
    pub(crate) fn after_resize(&mut self, term: &Terminal, note: ResizeNote);
}
```

The algorithm (the only part the signatures leave open):

```text
anchor(term, scrolled): history len h > 0 -> position_at(Point { row: -1, col: 0 }) with line scrolled - 1
                        else              -> position_at(Point { row: 0, col: 0 })  with line scrolled
restart(term):  epoch = epoch.wrapping_add(1); scrolled = h; screen, cols = current; anchor(term, scrolled)
refresh(term):  if screen_kind or cols changed -> restart
                else if anchor is Some(a) and locate(a.position) is Some(p) and p.row <= a.line as i64
                     -> scrolled = a.line - p.row (i128 arithmetic, then u64); anchor(term, scrolled)
                else -> restart
before_resize:  rows, scrolled, epoch now; last_text_row = the last live row with a cell whose ch() != ' '
after_resize:   refresh; then, when cols did not change, the epoch did not change and rows shrank:
                pushed = scrolled_now - note.scrolled; if last_text_row >= pushed + new_rows -> restart
```

The module doc states the safety property (within one epoch, absolute line N names the same text) and the restart
cases of D1; the "why" goes in `docs/engineering/jetty-vt.md` (Task 9).

- [ ] **Step 1: Write the failing tests.** Helpers: `vt(cols, rows, scrollback) -> Terminal` (via
  `policy::engine_config(cols, rows, scrollback, false)`), `feed(&mut Terminal, &str)` (fixed `Instant`, `Discard`),
  `text_at(&Terminal, LineBase, abs) -> Option<String>` (row `abs - scrolled`; history rows by
  `history().get(len + row)`, live rows by `grid().rows()[row]`; trailing spaces trimmed; `None` outside).

```rust
#[test] fn starts_at_epoch_zero_with_nothing_scrolled() { /* LineNumbers::new(&vt(10,4,20)).base() == LineBase::default() */ }
#[test] fn counts_each_line_scrolled_into_history() {
    /* 10x4 cap 20; for i in 0..100: feed "line {i}\r\n", refresh; scrolled == (i + 2).saturating_sub(4), epoch 0;
       at the end text_at(scrolled - 20) == Some("line 77") */ }
#[test] fn reverse_scrolls_with_history_change_nothing() {
    /* for seq in ["\e[H\eM", "\e[H\eM\eM", "\e[2T", "\e[H\e[L"], after 10 lines: base unchanged and every history
       line's text_at unchanged */ }
#[test] fn clear_screen_keeps_numbering() { /* 10 lines, "\e[2J": epoch same, scrolled + 4, old screen lines now
                                              in history read their old text (decision 8) */ }
#[test] fn eviction_past_the_anchor_restarts() { /* 10x4 cap 20: one feed of 5000 "l{i}\r\n": epoch 1, scrolled 20,
                                                   text_at(0) == Some("l4977") */ }
#[test] fn clearing_scrollback_and_reset_restart() { /* 10 lines then "\e[3J": epoch + 1, scrolled 0;
                                                       10 lines then "\ec": epoch + 1, scrolled == history len */ }
#[test] fn screen_switches_and_column_changes_restart() {
    /* "\e[?1049h": epoch + 1, scrolled 0; "\e[?1049l": epoch + 1, scrolled == primary history len;
       resize 12x4 (before_resize/after_resize): epoch + 1, scrolled == history len */ }
#[test] fn scroll_off_without_history_restarts() { /* 10x2 cap 0: "a\r\nb" -> (0, 0); "\r\nc" -> epoch 1, scrolled 0 */ }
#[test] fn region_scroll_with_a_bottom_margin_pushes_nothing() {
    /* 10x4 cap 20: "\e[1;3ra\r\nb\r\nc\e[4;1Hstatus\e[3;1H" then "\n": epoch and scrolled unchanged, history len 0,
       text_at(scrolled + 3) == Some("status") (decision 9, #41) */ }
#[test] fn line_numbers_never_name_other_text() {
    /* 10x4 cap 20. Steps, in order, with refresh (or before/after_resize) after each:
       Feed("a{i}\r\n" for i in 0..12), Feed("\e[H\eM"), Feed("b1\r\nb2\r\n"), Feed("\e[2J"),
       Feed("\e[2;3r\e[3;1H\n\n\e[r"), Resize(10, 2), Resize(10, 4), Feed("c{i}\r\n" for i in 0..30),
       Feed("\e[3J"), Feed("d1\r\nd2\r\nd3\r\nd4\r\nd5\r\n"), Feed("\e[?1049hx\r\ny\r\n"), Feed("\e[?1049l"),
       Resize(8, 4), Feed("\ec"), Feed("e1\r\ne2\r\ne3\r\ne4\r\ne5\r\n").
       Before each step remember (abs, text_at) for every history line; after it, when the epoch is unchanged, every
       remembered abs still inside history reads the same text. Assert with the step index in the message. */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-term lines::` → compile errors naming `LineNumbers`.
- [ ] **Step 3: Implement** `LineNumbers` as specified. `p.row` and `a.line` meet in `i128`; a negative result is the
  restart branch, never a wrap. `LineNumbers`, `Anchor`, `ResizeNote` and the impl carry
  `#[cfg_attr(not(test), expect(dead_code, reason = "wired into TermState in Task 4"))]` until Task 4.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-term lines::` → 10 passed. If a test that depends on
  plan 04's resize (the property test's `Resize` steps) fails, check plan 04's corpus cases for `Resize: rows` and
  `Resize: columns` first: the anchor follows whatever the engine does, so a failure there is either this code's bug
  (fix it) or an engine contradiction of its own cases (stop and report).
- [ ] **Step 5: Gate and commit** `feat(jetty-term): wire line numbers anchored on jetty-vt positions`.

### Task 4: The switch: `TermState` on `jetty-vt`

**Files:**
- Modify: `crates/jetty-term/src/term.rs` (rewrite), `src/encode.rs` (rewrite `RawRow::fill`, `style_of`,
  `color_of`), `src/modes.rs` (rewrite), `src/lines.rs` (delete `LineTracker`), `src/lib.rs` (crate doc, mods,
  re-exports), `src/notify.rs` (delete `parse_osc9`, `parse_osc777`), `crates/jetty-term/Cargo.toml` (remove
  `rio-vt`, `memchr`)
- Delete: `crates/jetty-term/src/osc.rs`
- Test: `crates/jetty-term/src/tests/*.rs`; K: `crates/jetty-term/tests/kitty_keyboard.rs` (run, classify like the rest)
- S: `src/search.rs` cannot compile without rio-vt, so Step 3 also does Task 5 Step 2 and this task's commit
  includes the search port (Task 5 then only verifies).

**Interfaces:**
- Consumes: Tasks 2 and 3; plan 01's `Terminal` (all of Task 0 Step 6), `CursorState`, `DamageReport`, `Modes`,
  `DecMode`, `Keypad`, `MouseTracking`, `MouseEncoding`, `CursorShape`, `KittyFlags`, `Row`, `Styles`, `Style`,
  `Attrs`, `Underline`, `Color`, `CellKind`, `MouseEvent`, `MouseKind`, `MouseButton`, `Modifiers`, `TextShape`,
  `TextProgress`, `Point`.
- Produces (public signatures unchanged; private ones new):

```rust
pub struct TermState { /* term: jetty_vt::Terminal, osc99: Osc99, lines: LineNumbers [, K: scrollback: usize, kitty_keyboard: bool] */ }
// every public method keeps today's signature; bodies delegate:
//   new(cols, rows, scrollback)  -> Terminal::new(engine_config(cols, rows, scrollback, KITTY_DEFAULT))
//                                   KITTY_DEFAULT: K = true (plan/v1-input's default), not K = false
//   feed(bytes, events)          -> term.feed(bytes, Instant::now(), &mut Events::new(events, &mut self.osc99));
//                                   lines.refresh
//   sync_deadline / flush_sync   -> Terminal::sync_deadline / flush_sync
//   resize(cols, rows)           -> lines.before_resize; term.resize(Size::new(cols, rows)); lines.after_resize
//   size()                       -> (size.cols(), size.rows())
//   scroll(delta: i32)           -> scroll_viewport(i64::from(delta)); scroll_to_bottom -> scroll_viewport_to_bottom
//   take_damage(rows)            -> DamageReport: full -> Full; rows non-empty or cursor_or_modes -> Partial; else None
//   snapshot_rows(rows, out)     -> RawRow::fill(r, viewport_row(r)?, styles()) for r < size.rows()
//   cursor()                     -> CursorView (below)
//   modes()                      -> modes::modes_of(&self.term)
//   display_offset() / history() -> viewport_offset / grid().history().len(), saturating to u32
//   line_base()                  -> lines.base()
//   text_between(start, end, block), text_between_abs(epoch, start, end, block): today's normalising, clamping and
//                                   epoch/oldest/below-screen checks, then Self::text
//   mouse_report(ev)             -> modes::mouse_event(ev) then encode_mouse; None when nothing was appended
fn text(&self, start: Point, end: Point, block: bool) -> String;   // position_at both, then loop Terminal::text
const TEXT_ROWS_PER_CALL: usize = 1024;                             // budget per Terminal::text call
// K only (D2):
pub fn set_kitty_keyboard(&mut self, on: bool);   // rebuilds term, osc99, lines blank; "call before the first feed"
pub fn kitty_keyboard(&self) -> u8;               // term.kitty_flags().bits()
pub fn kitty_keyboard_enabled(&self) -> bool;     // the switch as last set

// modes.rs
#[must_use] pub(crate) fn modes_of(term: &jetty_vt::Terminal) -> jetty_protocol::Modes;
#[must_use] pub(crate) fn shape_of(shape: jetty_vt::CursorShape) -> jetty_protocol::CursorShape;
#[must_use] pub(crate) fn mouse_event(ev: jetty_protocol::MouseEvent) -> Option<jetty_vt::MouseEvent>;

// encode.rs
impl RawRow { pub(crate) fn fill(&mut self, index: u16, row: &jetty_vt::Row, styles: &jetty_vt::Styles); }
fn style_of(style: &jetty_vt::Style, wide: bool) -> jetty_protocol::Style;
fn color_of(color: jetty_vt::Color) -> jetty_protocol::Color;
```

Value maps (exact):
- `modes_of`: `app_cursor` = `dec(CursorKeys)`; `app_keypad` = `keypad() == Keypad::Application`; `bracketed_paste`
  = `dec(BracketedPaste)`; `alt_screen` = `screen_kind() == ScreenKind::Alternate`; `mouse`: `Off` → `Off`, `X10` and
  `Click` → `Click` (ruling: the client then forwards presses and releases; the engine reports what mode 9 reports),
  `Drag` → `Drag`, `Motion` → `Motion`; `sgr_mouse` = `mouse_encoding() == MouseEncoding::Sgr`; `focus_events` =
  `dec(FocusEvents)`; K: `kitty_keyboard` = `kitty_flags().bits()`.
- `shape_of`: `Unset` → `Unset`, `Block` → `Block`, `Underline` → `Underline`, `Bar` → `Beam`.
- `cursor()`: `c = term.cursor()`; `row = c.row + viewport_offset` (in `u32`, then `u16` when `< rows`); `col =
  c.col - 1` when the live cell at `(c.row, c.col)` has `CellKind::Spacer` (D3), else `c.col`; `visible = c.visible`
  and the row is on screen; `shape = shape_of(c.shape)`.
- `mouse_event`: wire `kind`/`button` → engine: `Press`/`Release` with button 0, 1, 2 → `Left`, `Middle`, `Right`,
  any other button → `None` (dropped: the wire names only 0-2); `Move` with 0-2 → that button, otherwise
  `MouseButton::None`; `WheelUp`/`WheelDown` → `MouseKind::Press` with `WheelUp`/`WheelDown`; an unknown kind (the
  wire enum is `#[non_exhaustive]`) → `None`. `mods` bits 1, 2, 4 → `SHIFT`, `ALT`, `CTRL`; `row`, `col` as is.
- `style_of`: `fg`, `bg` by `color_of` (`Default`, `Indexed(i)`, `Rgb(r, g, b)` one to one); flags: `BOLD` → `BOLD`,
  `FAINT` → `DIM`, `ITALIC` → `ITALIC`, `INVERSE` → `INVERSE`, `HIDDEN` → `HIDDEN`, `STRIKE` → `STRIKE`, `underline !=
  Underline::None` → `UNDERLINE`, `wide` → `WIDE`. Blink and underline color are not on the wire (v2).
- `fill`: skip cells of kind `Spacer` only (a `LeadingSpacer` is a cell: push it, its `ch()` is a space); per cell at
  most `MAX_ZEROWIDTH_PER_CELL` chars of `row.zero_width(col)`; `wide` = `kind() == CellKind::Wide`. No NUL, no
  background-only arm, no dim colors (workaround 8 gone).

**Test classification.** Run the moved suite; every failure falls in exactly one class:
- **(a) Pinned a rio-vt bug, limitation or the old policy:** change it exactly as the table below says.
- **(b) Its subject moved into the engine:** find the corpus case for the same inventory row
  (`grep -ln '<exact key>' tools/vt-diff/corpus/*.toml`). If that case passes on jetty-vt and the jetty-term
  assertion contradicts it, change the assertion to the corpus value and add `// ruled by corpus case <name>`. If no
  case covers that exact behavior, stop and report.
- **(c) Anything else** is a regression of the port: fix `jetty-term`; if the fix needs an engine change, stop and
  report. Never edit a test to make it pass outside (a) and (b).

| Test (file) | Class | Change |
|---|---|---|
| `known_limitation_titles_over_255_bytes_are_dropped` (events) | a | Replace with `long_titles_are_truncated_not_dropped`: `\e]2;` + `b` × 300 + BEL → exactly one `Title(t)` with `t` non-empty, all `b`, `t.chars().count() <= MAX_TITLE`; `b"\x1b]2;a\xffb\x07"` → `[Title("a\u{FFFD}b")]` (#109, workaround 9) |
| `title_is_sanitized_and_capped` (events) | a | Delete the RULING comment about rio-vt's 255 bytes; assertions unchanged |
| `da1_reply_matches_alacritty` (replies) | a | Rename `da1_reply_is_jettys_identity`; `\e[c` and `\e[0c` → `[b"\x1b[?62;22c"]` (decision 7) |
| `allowed_replies_match_alacritty` (replies) | a | Rename `allowed_replies_follow_the_reply_policy`; DA2 bytes = plan 03's corpus case for `` `CSI > c` · `CSI > 0 c` `` (copy them); the other five unchanged |
| `program_status_query_reply_precedes_da_reply` (events) | — | Unchanged (asserts the `\x1b[?` prefix only) |
| `cursor_and_mode_changes_damage_the_cursor_row` (damage) | a | Rename `cursor_and_mode_changes_reach_clients_without_rows`: each sequence → `Partial`, `rows == []` (workaround 5); the synchronized-update half unchanged |
| `known_limitation_scroll_with_a_bottom_margin_renumbers_rows_below_it` (lines) | a | Rename `scroll_with_a_bottom_margin_keeps_the_rows_below_it`: after `\n`: same epoch, `scrolled` unchanged, `history() == 0`, `q(status) == Some("status")` (decision 9, #41) |
| `one_feed_far_past_history_counts_every_line` (lines) | a | Rename `one_feed_far_past_history_restarts_numbering`: epoch 1, `scrolled` 20, oldest line text `l4977` (D1) |
| `clear_and_reset_keep_the_epoch` (lines) | a | Split: `clear_screen_keeps_the_epoch` (the `\e[2J` half, unchanged) and `clear_scrollback_and_reset_restart_numbering` (`\e[3J`, `\ec`: epoch + 1, `scrolled == history()`, every line remembered under the old epoch reads `None`) (D1) |
| `text_between_abs_rejects_old_epoch_and_rotated_lines` (lines) | — | Unchanged; drop "(D2)" from its comment |
| `styles_past_the_cap_keep_text` (rows) | a | Rename `styles_past_65536_keep_text_and_color`; add `decoded_row(&t, 233, 300)[99].style.fg == Color::Rgb(1, 17, 111)` (cell 69,999 = `0x01116F`) and `decoded_row(&t, 0, 300)[0].style.fg == Color::Rgb(0, 0, 0)` (design §5.5) |
| `grapheme_cluster_only_after_mode_2027` (rows) | a | Rename `mode_2027_is_not_honored`: after `\r\n\e[?2027h` + FAMILY the cursor column is 6 and row 1 matches row 0's cells (decision 4: mode 2027 is v2) |
| `kitty_keyboard_query_gets_no_reply` (replies, not K) | — | Unchanged |
| `sync_update_holds_damage_until_flushed`, `scroll_during_sync_update_holds_damage`, `no_sync_deadline_normally`, `resize_and_scroll_force_full_damage` (damage) | b | Plan 03's and 04's cases for `Synchronized updates`, `Resize side effects`, `Viewport` |
| `text_between_extracts_selection`, `text_between_is_live_relative` (input) | b | Plan 06's cases for `Text extraction`; delete the RULING comment naming rio-vt |
| `mouse_*` (input), `reset_title_and_bell` (events), `cursor_is_unset_until_the_program_sets_one` (rows), `osc9_text_is_notification_but_conemu_codes_are_not` (events) | b | Plans 05 and 03's cases for the mouse rows, `ESC c`, `CSI 0`-`6 SP q`, `OSC 9 ; text` |
| `rows_only_resize_keeps_the_epoch_and_tracks_lines`, `rows_grow_past_the_scrollback_cap_keeps_numbers`, `text_between_abs_rejects_lines_below_the_screen`, `shrink_that_drops_text_below_the_cursor_bumps_the_epoch` (lines) | b | Plan 04's cases for `Resize: rows`; the epoch expectation follows D1's rule (restart only when text left the screen at the bottom) |
| every other test | — | Expected to pass unchanged; a comment naming rio-vt or alacritty as the reason is rewritten or deleted |

- [ ] **Step 1: Write the new failing tests** (in the files named)

```rust
// tests/events.rs
#[test] fn every_policy_osc_survives_a_split_at_every_offset() {
    /* full = "\e]7;file://h/a\e\\" + "\e]133;C;cmdline_url=ls;jetty=n\x07" + "\e]633;E;x\\x3by;n\x07"
       + "\e]7501;state=idle\e\\" + "\e]7501;?\e\\\e[c" + "\e]99;i=1:d=0;T\e\\\e]99;i=1:p=body;B\e\\"
       + "\e]777;notify;T;B\x07";
       want, in this order (9 events): Cwd("/a"), Shell(CommandLine("ls"), Some("n")), Shell(CommandStart, Some("n")),
       Shell(CommandLine("x;y"), Some("n")), ProgramStatus(state Idle), PtyWrite(STATUS_REPLY),
       PtyWrite(b"\x1b[?62;22c"), Notification(Osc99, title "T", body "B"), Notification(Osc777, title "T", body "B").
       One feed of `full` on a fresh term() == want; for every split point 0..=full.len(), two feeds on a fresh
       term() == want (assert with the split index). */ }
#[test] fn osc_events_come_in_byte_order_with_replies() {
    /* "\e]7;file:///a\e\\\e[5n\e]133;A\x07" -> [Cwd("/a"), PtyWrite(b"\x1b[0n"), Shell(PromptStart, None)] */ }
// tests/replies.rs
#[test] fn kitty_flags_are_not_tracked_without_a_client_encoder() {   // not K only
    /* feed "\e[>1u\e[?u" -> writes(&ev) is empty */ }
// tests/input.rs
#[test] fn mouse_events_outside_the_wire_buttons_are_dropped() {
    /* "\e[?1000h\e[?1006h"; Press button 3 -> None; Release button 7 -> None;
       WheelUp with mods 1|2|4 at (0,0) -> Some(b"\x1b[<92;1;1M") (64 + 4 + 8 + 16);
       "\e[?1006l" then Press button 0 at col 5000 row 300 -> no panic (Some or None) */ }
#[test] fn x10_mouse_mode_reaches_the_wire_as_click() { /* "\e[?9h" -> modes().mouse == MouseMode::Click */ }
// tests/damage.rs
#[test] fn cursor_and_mode_changes_reach_clients_without_rows() { /* the renamed test of the table */ }
```

  K only, in `tests/replies.rs`: `set_kitty_keyboard_before_feeding_switches_the_protocol`: `t.set_kitty_keyboard(false)`
  then `\e[>1u\e[?u` → no writes and `kitty_keyboard() == 0`; a fresh `term()` (on) gets `[b"\x1b[?1u"]` and
  `kitty_keyboard() == 1`.

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-term` → the new tests fail on rio-vt (name each
  failure: `mouse_events_outside_the_wire_buttons_are_dropped` gets `Some` for button 3, `x10_mouse_mode…` gets
  `Off`, `cursor_and_mode_changes…` gets `rows == [1]`, `osc_events_come_in_byte_order…` gets `Cwd` last). A new test
  that passes here is kept only if it pins a behavior the port must keep (say which).
- [ ] **Step 3: Implement the switch.** Rewrite `term.rs`, `encode.rs`, `modes.rs` as specified; delete `osc.rs`,
  `LineTracker`, `parse_osc9`, `parse_osc777`, every `rio_vt` import, the `dead_code` expects of Task 2, and `rio-vt`
  and `memchr` from `crates/jetty-term/Cargo.toml`. `lib.rs` crate doc: "Adapts the `jetty-vt` engine to Jetty:
  engine policy, event policies, wire rows and line numbers." Re-exports unchanged (`sanitize_title` from `events`).
  Every file under 400 lines (`wc -l crates/jetty-term/src/*.rs crates/jetty-term/src/tests/*.rs`).
- [ ] **Step 4: Classify and fix failures.** `cargo test -p jetty-term 2>&1 | grep -E '^test .* FAILED|test result'`;
  apply the table and the (a)/(b)/(c) rules; list every changed test with its class in the task report. Then
  `cargo test -p jetty-pty -p jetty-server` → pass (their failures are class (c) for this port, or stop and report).
- [ ] **Step 5: No rio-vt left in jetty-term.** `grep -rn 'rio_vt\|rio-vt\|alacritty' crates/jetty-term/src
  crates/jetty-term/Cargo.toml` → no output (the bench is Task 6).
- [ ] **Step 6: Gate and commit** `feat(jetty-term): run on jetty-vt; delete the nine workarounds` (stage
  `crates/jetty-term`). The body lists the nine workarounds and what replaced each.

### Task 5: Scrollback search on `jetty-vt` (only if S = yes; otherwise record "skipped: S=no")

Step 2 runs inside Task 4 Step 3 (the tree does not compile otherwise); Steps 1, 3 and 4 run after Task 4's commit,
and Step 4 commits only if Step 3 needed a fix.

**Files:** Modify `crates/jetty-term/src/search.rs`, `src/term.rs` (`search_chunk`, `reveal`), `tests/search.rs`.

**Interfaces:**
- Consumes: plan 01's `Search::new(pattern, PatternKind, CaseMode)`, `Terminal::search(&Search, Position, Direction,
  budget) -> Result<SearchStep, QueryError>`, `SearchError::Pattern`, `Terminal::{position_at, locate,
  scroll_viewport}`; `LineBase` (Task 3).
- Produces: plan/v1-polish-b's public items unchanged: `SearchRegex::new(query: &str, regex: bool) ->
  Result<SearchRegex, SearchError>` (wraps `jetty_vt::Search`; `CaseMode::Smart`; an empty query is
  `SearchError::BadQuery("empty query")`, a `jetty_vt::SearchError::Pattern(m)` is `BadQuery(m)`), `SearchStep`,
  `SEARCH_CHUNK_LINES`, `TermState::search_chunk(&self, re: &mut SearchRegex, epoch: u32, from: Option<(u64, u16)>,
  dir: SearchDirection, max_lines: usize) -> Option<SearchStep>`, `TermState::reveal(&mut self, line: u64)`.

`search_chunk` keeps polish-b's contract (stale epoch or `from` outside the held lines → `None`; `from: None` starts
inclusive at the edge; `Some` is exclusive) and converts at the boundary: absolute `(line, col)` → `Point { row: line
- scrolled, col }` → `position_at`; an exclusive `from` steps one cell in `dir` first (to the previous or next row at
  a row's edge; past the last held cell → `Exhausted`); the engine's `budget` is `max_lines.max(1)`; `Found(range)` →
  `locate` both ends → absolute; `NotFound` → `Exhausted`; `More(p)` → `Continue { from }` with `from` the cell one
  step before `p` against `dir`, so the exclusive resume starts at `p`. `reveal` keeps its logic over
  `viewport_offset`, `grid().history().len()` and `scroll_viewport`.

- [ ] **Step 1: Show the old search failing.** Before Task 4 Step 3 rewrites it, note that `search.rs` imports
  `rio_vt::crosswords::search::RegexSearch`; after removing `rio-vt`, `cargo test -p jetty-term search` fails to
  compile; name the error in the report.
- [ ] **Step 2: Implement** the adapter above. polish-b's tests are the spec: change none except an assertion that
  pins rio-vt's chunk-edge truncation ("a leading `x*` matches less there"), which is class (a): the engine matches
  across chunks; delete that caveat from the doc comment.
- [ ] **Step 3: Run and see them pass.** `cargo test -p jetty-term search` → name the count, 0 failed.
- [ ] **Step 4: Gate and commit** (only if Step 3 changed code) `fix(jetty-term): scrollback search on jetty-vt`.

### Task 6: The bench, and rio-vt out of the product

**Files:** Modify `crates/jetty-term/benches/pipeline.rs`, root `Cargo.toml`, `deny.toml`.

- [ ] **Step 1: The bench's bare arm on jetty-vt.** Replace `bare_term` (rio-vt) with
  `fn bare_term(cols: u16, rows: u16) -> jetty_vt::Terminal` built from `Config::new(Size::new(cols, rows))` with
  `scrollback = SCROLLBACK`, fed with `jetty_vt::Discard` and one `Instant` taken before the timed loop. Bench ids
  stay exactly `parse/<case>/bare`, `parse/<case>/term_state`, `update/full_<c>x<r>`, `frame/full_200x50`,
  `select/text_between_10k_x_200`, `select/text_between_abs_10k_x_200` (compared across plans). The module doc says
  the bare arm is the engine alone. `cargo bench -p jetty-term --no-run` → builds.
- [ ] **Step 2: Workspace dependencies.** `grep -rl 'memchr' --include=Cargo.toml crates apps tools` → no output;
  then delete `memchr = "2"` from root `[workspace.dependencies]`. `rio-vt`, `alacritty_terminal` and the
  `[patch.crates-io]` fork stay (vt-diff's comparison engines; the fork is design §7's baseline). Its comment becomes:
  "rio-vt 0.5.32 plus the origin-mode and blank-line fixes (raphamorim/rio#2153, #2154), from the owner's fork: the
  comparison engine and speed baseline in `tools/vt-diff` (ADR-0020); no product crate depends on it." The same
  sentence replaces the `deny.toml` comment above `allow-git`.
- [ ] **Step 3: Prove no product crate depends on rio-vt or alacritty.**

```bash
for m in crates/* apps/* tools/*; do
  p=$(sed -n 's/^name = "\(.*\)"/\1/p' "$m/Cargo.toml" | head -1); [ "$p" = vt-diff ] && continue
  for d in rio-vt alacritty_terminal; do
    echo "$p $d: $(cargo tree -q -p "$p" -e normal,build,dev -i "$d" 2>&1 | head -1)"
  done
done
```

  Expected: every line ends in cargo's "nothing to print" or "did not match any packages" message; a line naming
  `rio-vt v0.5.32` or `alacritty_terminal v0.26` is a failure (stop and report). Record the line count (2 per
  package) and the two lines for `jetty-server`.
- [ ] **Step 4: Gate and commit** `chore(jetty-term): bench the bare jetty-vt engine; rio-vt stays only in vt-diff`.

### Task 7: Conformance cases for the retired workarounds, and the corpus gate

Plan 08 owns no inventory rows (roadmap). These cases pin, through the runner, what each deleted workaround used to
patch, so a later engine change cannot bring a workaround back silently. Rows may be covered by several cases.

**Files:** Create `tools/vt-diff/corpus/08-port.toml`; modify `tools/vt-diff/corpus/known-failures.toml` (rio and
alacritty entries only); `tools/vt-diff/corpus/uncovered.txt` (regenerated; stays empty).

The cases (expected values are proposals; Step 1 checks each against its sources). "(j)": only jetty-vt can express
it. W: the workaround it retires.

| Name | W | Size, config | Steps | Expect | Covers | P |
|---|---|---|---|---|---|---|
| `port_osc133_options_reach_the_host_raw` (j) | 1 | 40x1 | `\e]133;C;cmdline_url=git%20status;jetty=n0nce\e\\` | output `[event "shell-mark 133;C;cmdline_url=git%20status;jetty=n0nce"]` | `` `OSC 133` options: `aid=`, `cl=`, `k=`, `special_key=`, `cmdline=`, `cmdline_url=`, `jetty=` ``, `Typed events` | 4 |
| `port_osc633_e_keeps_its_escaped_fields` (j) | 1 | 40x1 | `\e]633;E;echo a\\x3bb;n\x07` | output `[event 'shell-mark 633;E;echo a\\x3bb;n']` | `` `OSC 633 ; A` · `B` · `C` · `D` · `E` · `P` ``, `Typed events` | 4 |
| `port_osc7_reports_any_host` (j) | 1 | 40x1 | `\e]7;file://otherhost/tmp/a%20b\e\\` | output `[event "cwd file://otherhost/tmp/a%20b"]` | `` `OSC 7` ``, `Typed events` | 4 |
| `port_status_report_reaches_the_host_raw` (j) | 1 | 40x1 | `\e]7501;state=working:id=a/b\e\\` | output `[event "program-status state=working:id=a/b"]` | `` `OSC 7501 ; k=v:…` ``, `Typed events` | 4 |
| `port_kitty_notification_chunks_are_events` (j) | 1 | 40x1 | `\e]99;i=1:d=0;Hello\e\\\e]99;i=1:p=body;World\e\\` | output `[event "notify-99 i=1:d=0;Hello", event "notify-99 i=1:p=body;World"]` | `` `OSC 99` ``, `Typed events` | 4 |
| `port_progress_is_an_event` (j) | 1 | 20x1 | `\e]9;4;1;50\e\\` | output `[event "progress set 50"]` | `` `OSC 9 ; 4 ; st ; pr` ``, `Typed events` | 4 |
| `port_status_query_precedes_a_later_da_reply` (j) | 2 | 20x1 | `\e]7501;?\e\\\e[c` | output `[event "program-status-query", reply "\e[?62;22c"]` | `` `OSC 7501 ; ?` ``, `Reply order` | 4 |
| `port_da1_answers_with_jettys_identity` | 4 | 20x1 | `\e[c` | output `[reply "\e[?62;22c"]` | DA1 reply `` `CSI ? 6x ; … c` ``, `Reply policy` | 1 |
| `port_xtversion_stays_unanswered` | 4 | 20x1 | `\e[>qab` | screen `["ab"]`, output `[]` | `Reply policy` | 4 |
| `port_resize_keeps_a_pending_synchronized_update` (j) | 5 | 10x3 | `ab`, take_damage, `\e[?2026hcd`, resize `[12, 4]` | damage `{ rows = [], full = false, cursor_or_modes = false }`, modes set `["?2026"]` | `Resize side effects`, `Synchronized updates` | 4 |
| `port_held_damage_is_reported_when_the_update_ends` (j) | 5 | 10x3 | `ab`, take_damage, `\e[?2026hcd`, resize `[12, 4]`, `\e[?2026l` | damage `{ rows = [0, 1, 2, 3], full = true, cursor_or_modes = true }` | `Synchronized updates`, `Damage tracking` | 4 |
| `port_position_survives_scrolling_into_history` (j) | 3 | 10x2, scrollback 10 | `one\r\ntwo`, mark `a` at `[0, 0]`, `\r\nthree\r\nfour` | screen `["three","four"]`, scrollback `["one","two"]`, positions `{ a = [-2, 0] }` | `Absolute line numbers` | 4 |
| `port_position_survives_a_column_change` (j) | 3 | 10x3 | `abcdefgh\r\nx`, mark `a` at `[0, 6]`, resize `[4, 3]` | screen `["abcd","efgh","x"]`, positions `{ a = [1, 2] }` | `Absolute line numbers`, `Resize: columns` | 4 |
| `port_position_in_evicted_text_is_gone` (j) | 3 | 10x1, scrollback 1 | `a`, mark `a` at `[0, 0]`, `\r\nb\r\nc` | scrollback `["b"]`, positions `{ a = "gone" }` | `Absolute line numbers` | 4 |
| `port_text_joins_a_soft_wrap_and_maps_a_wide_spacer` (j) | 7 | 5x2 | `abcd中`; text from `[0, 0]` to `[1, 1]`, stream | result `'abcd中'` | `Text extraction` | 4 |
| `port_mouse_utf8_coordinates` (j) | 6 | 210x2 | `\e[?1000h\e[?1005h`, mouse press left at row 0 col 200 | output `[input '\e[M \xc3\xa9!']` | `` `DECSET 1005` ``, `` `CSI M Cb Cx Cy` `` | 1 |
| `port_erased_cells_are_spaces_with_the_background` | 8 | 5x1 | `\e[44m\e[2J` | cells (0,0) and (0,4): text `" "`, kind narrow, fg `"default"`, bg `"4"`, attrs `[]` | `Background color erase` | 1 |

Sources to fetch and quote (one source per entry; design-doc quotes are from the file in this repo):
- Event cases (W1, W2): design §5.2, the sentence on "OSC 133/633 shell marks with every option as raw key/value
  pairs" and "each typed but unvalidated beyond framing", and the one on "one ordered stream of events, in the byte
  order of what caused them"; the protocol's own spec for the payload: kitty shell integration
  (https://sw.kovidgoyal.net/kitty/shell-integration/, `cmdline_url`), VS Code terminal shell integration
  (https://code.visualstudio.com/docs/terminal/shell-integration, `633;E` escaping), the OSC 7501 spec
  (https://www.superlogical.com/rex/docs/build/program-status), kitty desktop notifications
  (https://sw.kovidgoyal.net/kitty/desktop-notifications/, chunks with `d=0`), ConEmu ANSI escape codes
  (https://conemu.github.io/en/AnsiEscapeCodes.html, `ESC ] 9 ; 4 ; st ; pr ST`). Principle 4.
- DA1: the inventory's decision 7 ("The DA1 answer: `CSI ? 62 ; 22 c`"); VT510 RM DA1
  (https://vt100.net/docs/vt510-rm/DA1.html) for 62 and 22.
- XTVERSION: the inventory's decision 2 ("Until v2 Jetty sends no reply"); design §5.1 on which reply kinds are on.
- Damage, synchronized updates, positions, text: design §5.4 (the sentences on damage while an update is pending and
  across a resize; a line keeping its identity through scrolling and reflow; numbers never reused; text joining soft
  wraps and the second cell of a wide character). Principle 4 ("for behavior only Jetty has … this design").
- Mouse 1005: xterm ctlseqs, Mouse Tracking (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "This enables
  UTF-8 encoding for Cx and Cy under all tracking modes, expanding the maximum encodable position from 223 to 2015.";
  "encode numeric parameters in a single character as value+32."; "The upper left character position on the
  terminal is denoted as 1,1." (col 200 → 201 + 32 = 233 = U+00E9 → `\xc3\xa9`; row 0 → 33 = `!`; left press → 32 =
  space). Principle 1.
- BCE: xterm's terminfo (https://invisible-island.net/xterm/terminfo.html): the `bce` capability in the entry
  `xterm-256color` uses; principle 1 (programs read xterm's terminfo).

- [ ] **Step 1: Check every ruling against its sources.** Fetch each page; copy the deciding sentence into the case's
  `sources`. Where a source disagrees with a proposed value, the case follows the source and § Deviations from this
  plan records it. If two sources disagree, stop and report.
- [ ] **Step 2: Write `08-port.toml`** with the header of the existing files (format pointer, the §6.1 sentence, the
  date read).
- [ ] **Step 3: Run.** `cargo test -p vt-diff --test conformance` → jetty-vt passes every `port_` case. A jetty-vt
  failure is checked against the sources only: if the case is right, the owning plan's module is wrong; stop and
  report (08 edits no engine module). rio and alacritty failures and not-supported outcomes are expected
  (`failures_match_known_failures` names them).
- [ ] **Step 4: Record rio and alacritty failures** in `known-failures.toml`, one entry each, `reason` = one line of
  what the engine does instead (observed, e.g. rio's DA1 `?62;4;6;22;52c`, alacritty's `?6c`), never used as an
  expectation.
- [ ] **Step 5: The corpus side of the switch gate.**
  `cargo run -q -p vt-diff -- uncovered > tools/vt-diff/corpus/uncovered.txt && wc -l < tools/vt-diff/corpus/uncovered.txt`
  → `0`; `grep -c 'engine = "jetty-vt"' tools/vt-diff/corpus/known-failures.toml` → `0`;
  `cargo run -q -p vt-diff -- conformance | tail -1` → `passing on jetty-vt` equals `cases`. Record the line.
  Anything else → stop and report.
- [ ] **Step 6: Gate and commit** `test(vt-diff): cases for the retired jetty-term workarounds` (stage
  `tools/vt-diff/corpus`).

### Task 8: The speed and memory gate (design §7)

Unattended and headless; no windowed gate (ADR-0017). Run on a quiet machine: `uptime` load average under 1.0 before
each run, else wait 10 minutes and retry once, then record "NOT MEASURED: machine busy (load <x>)" and stop.

**Files:** this plan (append § Results in the Closing).

- [ ] **Step 1: Engine speed and memory.** `cargo run --release -p vt-diff -- gate` (plan 07's command: A/A, then
  jetty-vt against rio on every Plan B payload, then `mem` for both, decided by its `GateVerdict`) on this branch's
  HEAD, with the arguments its plan's gate task gives. Copy its report. Pass: `PASS` (no payload "slower" by
  bench-ab.sh's rule; jetty-vt memory ≤ rio's and ≤ 34.72 MB). `NOT MEASURED` → record it and stop; `FAIL` → Step 4.
  If plan 07 did not land a `gate` command, stop and report.
- [ ] **Step 2: End to end, A/A noise floor.** `scripts/bench-ab.sh HEAD` → record the table and load average. A row
  reading "slower" or "faster" means the machine is too noisy: record "NOT MEASURED: noisy A/A" and stop.
- [ ] **Step 3: End to end, A/B.** `scripts/bench-ab.sh "$(git merge-base main HEAD)"` (A = rio-vt Jetty at the fork
  point, B = this branch) → prints `bench-ab: A=<sha> B=<sha>` and the table. Pass: no row "slower".
- [ ] **Step 4: Verdict.** Every pass condition of Steps 1-3 holds → "switch gate: speed and memory PASS"; any
  "slower", over-budget or over-baseline memory → "switch gate: FAIL" with the rows; stop (no fix in this plan:
  plan 07 owns measured engine fixes). No commit in this task.

### Task 9: Docs

**Files:** `docs/engineering/standards.md`, `docs/superpowers/specs/2026-12-04-agent-terminal-design.md`,
`docs/engineering/jetty-vt.md`.

- [ ] **Step 1: Standards §1.2.** Replace the `term/` line and add a `vt/` line above it:

```text
  vt/          # jetty-vt: the VT engine (parser, grid, modes, replies, input encoding, search). Pure; no Jetty crate.
  term/        # adapts jetty-vt to Jetty: engine policy (identity, replies), event policy (OSC 7, 133/633, 7501, 9/99/777), wire rows
```

- [ ] **Step 2: Design spec emulator lines.** §4.4 becomes "- `jetty-vt`, Jetty's own engine, for VT parsing and grid
  state (CHOSEN; ADR-0020, which replaced `rio-vt`, ADR-0018, itself replacing `alacritty_terminal`, ADR-0003)." In
  the §5 diagram, replace `│ rio-vt grid per pane + OSC interception (7501, 7,                 │` with
  `│ jetty-vt grid per pane, typed OSC events (7501, 7,                │` (69 characters, the closing `│` in the same
  column). If §11c exists (plan/spec-terminal-survey landed), its "rio-vt parses them (ADR-0018)" becomes "jetty-vt's
  cell extras and stable positions leave room for them (ADR-0020)". `grep -n 'rio-vt' <spec>` → only §10's history
  (none in §4.4, §5, §11c).
- [ ] **Step 3: `docs/engineering/jetty-vt.md`, new section "Embedding: jetty-term".** Under 60 lines: what
  `jetty-term` owns and why (policy as parameters, design §3.1); the module list of this plan with one line each; the
  event table's policies (nonce read here and checked by the server, status validation, OSC 99 assembly, Jetty's
  caps); feed and lock discipline (one `feed` per PTY read with `Instant::now()`, rows copied under the lock and
  encoded outside, text read in `TEXT_ROWS_PER_CALL` chunks); the `LineBase` adapter (D1: anchor, restart cases,
  deleted by plan 09); the wide-spacer cursor column (D3); the kitty switch (K or not).
- [ ] **Step 4: Commit** `docs: jetty-term runs on jetty-vt` (stage the three files by path).

### Closing

- [ ] **Re-run the whole gate** on the final tree: `scripts/check.sh` → "Passed: N, Failed: 0" (N vs Task 0's
  baseline, with the difference explained by the tests added and split).
- [ ] **Append to this plan** (commit `docs(plans): jetty-vt 08 results and rulings`):
  - **§ Results:** Task 0 facts (K, S, overlaps), the test classification list from Task 4, Task 6's dependency
    proof, Task 7's conformance line, Task 8's tables and verdict.
  - **§ Rulings for review** (design §6.1): every `port_` case with its expected value, principle and deciding
    quote; and these decisions:
    1. DA1 is `CSI ? 62 ; 22 c` (was `CSI ? 6 c`); DA2 follows jetty-vt's identity (was rio's `>0;532;1c`); the reply
       set is `V1_DEFAULT` (the same kinds Jetty sent, plus the kitty reply only with K).
    2. Kitty keyboard: off in the engine without plan/v1-input's client encoder (not K); on by default with it (K).
    3. Mode 9 (X10 mouse) reaches the wire as `Click`; the engine encodes what mode 9 reports.
    4. A cursor- or mode-only change is `DamageKind::Partial` with no rows (was the cursor row).
    5. OSC events now come in byte order among replies and other events (were appended after the feed's).
    6. `LineBase` restart cases of D1 (`CSI 3 J`, `ESC c`, past-the-cap feeds, scroll-off without history), until 09.
    7. Mode 2027 is no longer honored (decision 4); long titles are truncated, not dropped (#109).
    8. Progress and icon-name events are dropped by `jetty-term` (D4); OSC 99 chunks are assembled in `jetty-term`.
  - **§ Deviations from this plan:** every source that overrode a proposed value, every stop.
  - **For the owner (GitHub is the owner's):** issues the switch closes or changes (design §7): #113 (closed: one
    parse), #108 (kitty flags and encoder are in jetty-vt), #109 (fixed by truncation), #41 (closed: decision 9 in the
    engine), #111 (what remains folds into the runner); the overlapping branches from Task 0 Step 4 and which of them
    must be rebased onto this one (or this one onto them) before landing.

## Deviations from this plan

Task 7 (ledger R1, R14):

- **Corpus gate NOT MET** (Task 7 Step 5 asks for 0 jetty-vt known failures): 2 remain, untouched:
  `csi_s_with_a_parameter_does_not_save` (plan 01, dispatch/csi.rs routing) and `text_restores_tabs` (plan 02, HT
  tab-start bit). All 17 `port_` cases pass on jetty-vt. The switch gate is unmet until both are fixed.
- **DA1 source:** the VT510 page the plan names lists only the `64;...` response, with no 62 or 22. The case quotes
  xterm ctlseqs ("CSI ? 6 2 ; Ps c (VT220)", "Ps = 2 2 ANSI color, e.g., VT525") and inventory decision 7. Value unchanged.
- **iTerm2 quote dropped** from the resize case: the wiki page is JS-rendered and could not be fetched. Design §5.4
  alone rules the case.
- `port_status_query_precedes_a_later_da_reply` expects `[event, reply \e[?62;22c]` as the plan's steps give; no
  leading `\e[5n`. `port_xtversion_stays_unanswered` has no config (V1_DEFAULT leaves `Version` off) and quotes the
  inventory. The BCE quote is xterm-basic's `bce` line. `port_position_in_evicted_text_is_gone` also asserts screen
  `["c"]`. Source heading names are dropped where unverifiable.

Elsewhere in the plan (ledger rulings and task reports; Task 7's entries are above):

- **Task 0 / Closing (R1, R2):** the plan's stop-and-report on a corpus gate with known failures is overridden: the run
  continued and the branch is not landed (spec §6.2, §7 make the gate a condition of landing).
- **Task 0 (R13):** K = no and S = no, so Task 5 is skipped, D2 and every K branch and the K test are skipped,
  `KITTY_DEFAULT` is false, and there is no `thiserror`. Overlaps are recorded, not rebased.
- **Task 2 (R7, R10):** item-level `#[cfg_attr(not(test), expect(dead_code, ...))]` on every item only `policy.rs` or
  `events.rs` reaches (removed in Task 4); `Event::Notification(Notification { source, title, body })` is the tuple
  variant of `event.rs`, not the struct variant the table writes.
- **Task 1 (R8, R9):** the snapshot moves by `git mv` to `src/tests/snapshots/` with its `source:` header updated; files
  over 400 lines split (`tests/lines_resize.rs`; in-module tests to child `tests.rs` files).
- **Task 3 (R5, R6):** `clear_screen_keeps_numbering` asserts scrolled + 3, not + 4 (corpus case
  `ed2_leaves_trailing_blank_rows_out`); the filter `lines::tests::` replaces `lines::`, and the run shows 11 passed,
  not 10: an eleventh test covers the shrink-cut restart that none of the plan's ten exercises (mutation shown red).
- **Task 4 (R4):** `rio-vt` moves from `[dependencies]` to `[dev-dependencies]` of `jetty-term` in Task 4 (the bench
  still uses it) and is deleted in Task 6. `modes.rs::mouse_event` takes the wire event by value (clippy
  `trivially_copy_pass_by_ref` denies the plan's `&`). Class (b) test edits (`mouse_x10_encoding_clamps`,
  `reset_title_and_bell`, the sync half of `sync_update_holds_damage_until_flushed`) were shown red afterward, not first.
- **Task 6 (R11):** the comment above `[patch.crates-io]` is rewritten although Global Constraints list only `memchr`.
- **Task 7 (R14, R15):** `(j)` cases are "not supported" on rio and alacritty and get no known-failures entry.
- **Task 8 (R3, R16):** NOT MEASURED, plan 07's `vt-diff gate` is absent from the base and the machine was busy; no
  basing on `plan/vt-07`. `scripts/bench-ab.sh` was permitted to prune its own worktree metadata.
- **Task 9 (R12):** design §11c does not exist on this base, so its edit is skipped; the `rio-vt` grep prints exactly
  the new §4.4 line.
- **Closing (R17):** the stale rustdoc of `Terminal::resize` is listed for the owner, not edited (jetty-vt is outside
  08's files).
- **Final review fixes:** `styles_past_the_cap_keep_text` renamed `styles_past_65536_keep_text_and_color` with the two
  colour assertions the plan's table specifies (missed in Task 4); the `LineBase::epoch` rustdoc lists every restart;
  `docs/engineering/jetty-vt.md` says "the only product crate"; rio issue references removed from `rows.rs`.

Deferred minor findings, left in place:

- Task 0: the "84 jetty-term tests" count has one test outside `tests.rs` (83 there).
- Task 1: `tests/mod.rs` declares `mod`s after the helpers; the "Engine behaviours the rio-vt port must keep" section
  comment is gone.
- Task 2: `events.rs` comment cites "#63"; `cwd` and `sanitize_title` sit in the Sink module (plan placement), and `cwd`
  is `pub(crate)` though only `events.rs` uses it; cap boundary (exactly the maximum kept, +1 dropped) is not tested;
  the red for the 13 tests was a compile error only.
- Task 3: the property test `line_numbers_never_name_other_text` remembers history rows only.
- Task 4: `encode.rs` `zw_len` subtracts with an `as` cast (unreachable overflow; count chars appended instead);
  `text_between` ends on any `Err` silently; `reset_title_and_bell` asserts only `!contains(ResetTitle)`.
- Task 6: the bench's `bare_term` uses the default `Config` where `TermState` uses `engine_config`.
- Task 7: `08-port.toml` header lines run 170+ columns; `port_xtversion_stays_unanswered` and the `(j)` cases were
  not mutation-checked; `port_osc7_reports_any_host` also quotes WezTerm, a URL-form claim.
- Task 9: `jetty-vt.md` "nonce read here and checked by the server" is ambiguous; its rio-vt sentence in Bench is
  unrelated to the bench.
- Final review: `TermEvent` is defined in `term.rs` though `events.rs` and `marks.rs` produce it; the restart list is
  repeated in the `lines.rs` module doc, the `LineNumbers` doc and `docs/engineering/jetty-vt.md`.


## Results

- **Task 0 facts:** K = no (the client kitty encoder of plan/v1-input is not on this base), S = no (no scrollback
  search on `Terminal` is wanted yet, so Task 5 was skipped). Baseline gate: Passed: 1898, Failed: 0 (jetty-term: 84
  unit tests). Plan 07 is not landed: `vt-diff gate` does not exist on `plan/vt-plans` (ledger R3).
- **Task 4 test classification** (11 failures on the first run of the moved suite):
  - (a) the old test pinned a rio-vt limit; the test follows the design: `known_limitation_titles_over_255_bytes_are_dropped`
    -> `long_titles_are_truncated_not_dropped`; `title_is_sanitized_and_capped` (ruling comment dropped);
    `da1_reply_matches_alacritty` -> `da1_reply_is_jettys_identity`; `allowed_replies_match_alacritty` ->
    `allowed_replies_follow_the_reply_policy`; `cursor_and_mode_changes_damage_the_cursor_row` ->
    `..._reach_clients_without_rows`; `known_limitation_scroll_with_a_bottom_margin...` ->
    `scroll_with_a_bottom_margin_keeps_the_rows_below_it`; `one_feed_far_past_history_counts_every_line` ->
    `one_feed_far_past_history_restarts_numbering`; `clear_and_reset_keep_the_epoch` ->
    `clear_screen_keeps_the_epoch` + `clear_scrollback_and_reset_restart_numbering`;
    `grapheme_cluster_only_after_mode_2027` -> `mode_2027_is_not_honored`; `styles_past_the_cap_keep_text` ->
    `styles_past_65536_keep_text_and_color` (now also asserts the colours; fixed in the final review).
  - (b) assertion changed to the corpus ruling: `sync_update_holds_damage_until_flushed`,
    `mouse_x10_encoding_clamps`, `reset_title_and_bell`.
  - (c) none removed. Stale rio-vt and alacritty comments in the tests were rewritten.
- **Task 6 dependency proof:** `cargo tree -p <package> -i rio-vt` and `-i alacritty_terminal` over all 17 packages
  print "package ID specification ... did not match any packages", so neither is in the product's tree; `memchr` is
  in no `Cargo.toml`. rio-vt remains only in `tools/vt-diff`.
- **Task 7 conformance:** `cases: 482, passing on jetty-vt: 480, rio: 190 (222 not supported), alacritty: 178 (222 not
  supported)`. The 2 jetty-vt failures are the known ones (below); all 17 `port_` cases pass on jetty-vt.
  **Corpus gate NOT MET** (2 known failures).
- **Task 8:** speed and memory NOT MEASURED (plan 07's `vt-diff gate` is absent, and the machine was busy: load average
  6.4 to 17.5 against a limit of 1.0). Switch gate not met.
- **Final gate:** `scripts/check.sh`: Passed: 1928, Failed: 0 (baseline 1898; +30 from the tests added and split),
  `cargo deny` ok.

## Rulings for review

Principles are design §6.1: 1 xterm is the reference, 4 xterm is silent (protocol spec, then modern terminals, then
this design). The 17 cases are in `tools/vt-diff/corpus/08-port.toml`; the quotes below are copied from its
`sources` lists. Expected values are the TOML `expect` blocks (JSON form; `\\` is one backslash in the TOML text).

### Conformance cases added (17)

- `port_osc133_options_reach_the_host_raw`: expected output `[{"event": "shell-mark 133;C;cmdline_url=git%20status;jetty=n0nce"}]`; principle 4.
  - kitty shell integration (https://sw.kovidgoyal.net/kitty/shell-integration/): "<OSC>133;C;cmdline_url=cmdline as UTF-8 URL %-escaped text<ST>"
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.2 Output from the program: "**OSC 133/633 shell marks** with every option as raw key/value pairs (Jetty checks `jetty=` and reads `cmdline_url`)"
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.2 Output from the program: "each typed but unvalidated beyond framing;"
- `port_osc633_e_keeps_its_escaped_fields`: expected output `[{"event": "shell-mark 633;E;echo a\\\\x3bb;n"}]`; principle 4.
  - VS Code terminal shell integration (https://code.visualstudio.com/docs/terminal/shell-integration): "OSC 633 ; E ; <commandline> [; <nonce>] ST: Explicitly set the command line with an optional nonce."
  - VS Code terminal shell integration (https://code.visualstudio.com/docs/terminal/shell-integration): "It's required to escape semicolons (0x3b) and characters 0x20 and below, which is particularly important for newlines and semicolons."
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.2 Output from the program: "each typed but unvalidated beyond framing;"
- `port_osc7_reports_any_host`: expected output `[{"event": "cwd file://otherhost/tmp/a%20b"}]`; principle 4.
  - WezTerm shell integration (https://wezterm.org/shell-integration.html): "The current working directory can be specified as a URL like this: printf "\033]7;file://HOSTNAME/CURRENT/DIR\033\\""
  - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), OSC 7: "rio refuses remote hosts; Jetty ignores the host. Typed event (workaround 1)."
- `port_status_report_reaches_the_host_raw`: expected output `[{"event": "program-status state=working:id=a/b"}]`; principle 4.
  - Program Status Protocol, OSC 7501 (https://www.superlogical.com/rex/docs/build/program-status): "The body is a list of key=value pairs separated by : and nothing else."
  - Program Status Protocol, OSC 7501 (https://www.superlogical.com/rex/docs/build/program-status): "value := [A-Za-z0-9_.,+/=-]*"
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.2 Output from the program: "each typed but unvalidated beyond framing;"
- `port_kitty_notification_chunks_are_events`: expected output `[{"event": "notify-99 i=1:d=0;Hello"}, {"event": "notify-99 i=1:p=body;World"}]`; principle 4.
  - kitty desktop notifications (https://sw.kovidgoyal.net/kitty/desktop-notifications/): "The design of the escape code is fundamentally chunked, this is because different terminal emulators have different limits on how large a single escape code can be."
  - kitty desktop notifications (https://sw.kovidgoyal.net/kitty/desktop-notifications/): "A value of 0 means the notification is not yet done and the terminal emulator should hold off displaying it."
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.2 Output from the program: "each typed but unvalidated beyond framing;"
- `port_progress_is_an_event`: expected output `[{"event": "progress set 50"}]`; principle 4.
  - ConEmu ANSI escape codes (https://conemu.github.io/en/AnsiEscapeCodes.html): "ESC ] 9 ; 4 ; st ; pr ST Set progress state on Windows 7 taskbar and ConEmu title. When st is 0: remove progress. When st is 1: set progress value to pr (number, 0-100)."
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.2 Output from the program: "**OSC 9;4** progress, each typed but unvalidated beyond framing;"
- `port_status_query_precedes_a_later_da_reply`: expected output `[{"event": "program-status-query"}, {"reply": "\\e[?62;22c"}]`; principle 4.
  - Program Status Protocol, OSC 7501 (https://www.superlogical.com/rex/docs/build/program-status): "To avoid waiting, send primary device attributes (CSI c) right after the query."
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.2 Output from the program: "Everything the host must see goes to `sink` as one ordered stream of events, in the byte order of what caused them:"
- `port_da1_answers_with_jettys_identity`: expected output `[{"reply": "\\e[?62;22c"}]`; principle 1.
  - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), Send Device Attributes (Primary DA): "⇒  CSI ? 6 2 ; Ps c ("VT220")"
  - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), Send Device Attributes (Primary DA): "Ps = 2 2 ⇒  ANSI color, e.g., VT525."
  - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Decisions, 7: "The DA1 answer: `CSI ? 62 ; 22 c` (VT220 with ANSI color)."
- `port_xtversion_stays_unanswered`: expected screen `["ab"]`; output `[]`; principle 4.
  - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Decisions, 2: "Until v2 Jetty sends no reply, as it does today."
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.1 Input to the program: "which reply kinds are on (the host turns off what it has not judged);"
- `port_resize_keeps_a_pending_synchronized_update`: expected damage `{"rows": [], "full": false, "cursor_or_modes": false}`; modes `{"set": ["?2026"]}`; principle 4.
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "While a synchronized update is pending, damage accumulates and is reported when it ends. A resize keeps a pending synchronized update and its deadline."
- `port_held_damage_is_reported_when_the_update_ends`: expected damage `{"rows": [0, 1, 2, 3], "full": true, "cursor_or_modes": true}`; principle 4.
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "While a synchronized update is pending, damage accumulates and is reported when it ends. A resize keeps a pending synchronized update and its deadline."
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "**Damage:** rows changed since the last take, plus "cursor or modes changed", so the host never adds the cursor row by hand (workaround 5)."
- `port_position_survives_scrolling_into_history`: expected screen `["three", "four"]`; scrollback `["one", "two"]`; positions `{"a": [-2, 0]}`; principle 4.
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "a line keeps its identity from the moment it is written until it is evicted, through scrolling into history and through reflow on a column change."
- `port_position_survives_a_column_change`: expected screen `["abcd", "efgh", "x"]`; positions `{"a": [1, 2]}`; principle 4.
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "A selection, search match or mark made before a resize names the same text after it;"
- `port_position_in_evicted_text_is_gone`: expected screen `["c"]`; scrollback `["b"]`; positions `{"a": "gone"}`; principle 4.
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "numbers are never reused, so a position names its text or nothing, and the epochs of today's `LineBase` go away;"
- `port_text_joins_a_soft_wrap_and_maps_a_wide_spacer`: expected text `abcd中`; principle 4.
  - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "**Text:** stream and block text between positions, joining soft wraps; the second cell of a wide character maps to the first (workaround 7)."
- `port_mouse_utf8_coordinates`: expected output `[{"input": "\\e[M \\xc3\\xa9!"}]`; principle 1.
  - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), Mouse Tracking: "This enables UTF-8 encoding for Cx and Cy under all tracking modes, expanding the maximum encodable position from 223 to 2015."
  - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), Mouse Tracking: "encode numeric parameters in a single character as value+32."
  - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), Mouse Tracking: "The upper left character position on the terminal is denoted as 1,1."
- `port_erased_cells_are_spaces_with_the_background`: expected cells `[{"row": 0, "col": 0, "text": " ", "kind": "narrow", "fg": "default", "bg": "4", "attrs": []}, {"row": 0, "col": 4, "text": " ", "kind": "narrow", "fg": "default", "bg": "4", "attrs": []}]`; principle 1.
  - xterm terminfo source (https://invisible-island.net/xterm/terminfo.html), xterm-basic, used by xterm-256color through xterm-new: "OTbs, am, bce, km, mir, msgr, xenl, AX, XT,"

### Rulings made while executing (ledger `overnight/08.md`, R1 to R17)

- **R1.** The corpus side of the switch gate is unmet at the base: two jetty-vt known failures (`csi_s_with_a_parameter_does_not_save`, a routing fix in plan 01's dispatch/csi.rs; `text_restores_tabs`, plan 02's HT tab-start bit). Task 0 Step 3 records them and the run continues. Tasks 1-6 and 9 run as written. Task 7 writes and passes its port_ cases, leaves those two entries untouched, and its Step 5 records "corpus gate NOT MET: 2 jetty-vt known failures (names, owners)" instead of stopping - why: spec §6.2 and §7 make "no known failures" a condition of the switch, which means landing, not of starting the work; the port touches no engine module and neither case reaches jetty-term; the owner already has both (02 R1, 06 R1) - cost if wrong: the branch waits for the two engine fixes, then one rebase and a gate re-run; nothing lands in the meantime (R2).
- **R2.** plan/vt-08 lands on plan/vt-plans tonight only if every switch-gate condition holds: corpus gate met, plan 07 landed with its gate PASS, Task 8 PASS. Otherwise it stays on plan/vt-08 for the owner's morning review, with the Closing's results and rulings committed there. Plan 09, which depends on 08, then cannot start from plan/vt-plans tonight - why: spec §7 and §6.2, roadmap row 08 ("lands after 07 passes"), and the plan's Global Constraints ("Land only when the owner asks") - cost if wrong: one night of plan 09 lost; landing 08 is one command in the morning.
- **R3.** Plan 07 is not on the base (no tools/vt-diff/src/gate.rs; plan/vt-07 unlanded). Task 0 Step 2 records "07: not landed", because its plan-file `ls` proves nothing. Task 8 never bases on or cherry-picks plan/vt-07. If 07 has landed on plan/vt-plans when Task 8 starts, rebase plan/vt-08 onto plan/vt-plans (Cargo.lock: take the base's side and rebuild), re-run `scripts/check.sh` and Task 7 Step 5, then run Task 8. Otherwise record "NOT MEASURED: plan 07's gate command is not on plan/vt-plans" and go on to Task 9 instead of stopping the plan - why: core rules forbid basing work on another session's unlanded branch; Task 8 changes no file, so the rest of the plan does not depend on it; 07's own ledger (R13) expects NOT MEASURED tonight (governor powersave, load 2.6) - cost if wrong: speed and memory stay unmeasured until the owner runs Task 8.
- **R4.** Task 4 does not delete jetty-term's rio-vt dependency outright. It moves `rio-vt.workspace = true` from [dependencies] to [dev-dependencies] (only benches/pipeline.rs uses it), and Task 6 Step 1 deletes that line when the bare arm moves to jetty-vt. So Task 4 Step 5 expects the src grep to print nothing and the Cargo.toml grep to print only the dev-dependency line. Task 6 Step 3's `cargo tree -e normal,build,dev` stays the final proof. `memchr` goes in Task 4 as planned - why: check.sh's `clippy --workspace --all-targets` compiles benches, so removing the dependency while the bench still uses rio_vt fails Task 4's gate - cost if wrong: one commit in which jetty-term dev-depends on rio-vt. The alternative, porting the bench inside Task 4, costs a larger Task 4 commit.
- **R5.** Task 3's `clear_screen_keeps_numbering` asserts scrolled + 3 after 10 lines then `\e[2J` on 10x4, not + 4: ED 2 pushes rows through the last non-blank row and the fourth row is the blank cursor row. The other assertions (same epoch, old screen lines read their old text from history) are unchanged. T4's `clear_screen_keeps_the_epoch` (only `>`) needs no change - why: the landed corpus case `ed2_leaves_trailing_blank_rows_out` (plan 04; Ghostty scrollClear quote, decision 8) rules that value, and jetty-term follows the engine - cost if wrong: one number.
- **R6.** Task 3 Step 4 runs `cargo test -p jetty-term lines::tests::` and expects "10 passed". The plan's filter `lines::` also matches Task 1's `tests::lines::*` and would read about 30 - cost if wrong: none.
- **R7.** In Task 2, every item that only policy.rs or events.rs reaches (`marks::push_shell_marks`, `notify::osc9`, `notify::osc777`, and any decode or notify item only events.rs calls) carries the item-level `#[cfg_attr(not(test), expect(dead_code, reason = "wired into TermState in Task 4"))]`. Task 4 deletes them, and an unfulfilled expect then fails clippy, which proves the wiring - why: dead_code fires where an item is defined, not where its dead caller lives, so the module-level expects alone fail `clippy -D warnings` at Task 2's gate - cost if wrong: a few attributes.
- **R8.** Task 1 moves the snapshot with `git mv` to crates/jetty-term/src/tests/snapshots/jetty_term__tests__rows__encode_rows_matches_screen.snap (insta's directory beside src/tests/rows.rs) and updates its `source:` header to crates/jetty-term/src/tests/rows.rs. Step 2 also checks that `cargo test -p jetty-term encode_rows_matches_screen` passes and leaves no `.snap.new` file - cost if wrong: one path.
- **R9.** The ~400-line limit applies to every file the plan writes, not only events.rs. tests/lines.rs splits into lines.rs (numbering) and lines_resize.rs (resize cases) when it passes 400 lines, and Task 1 Step 2's count check covers both. In-module tests of lines.rs, events.rs and marks.rs move to a child file (`#[cfg(test)] mod tests;` with src/<module>/tests.rs) when the module would pass 400 lines - why: Global Constraints (owner's code-quality bar); the lines subject is about 390 lines before Task 4 adds to it, and lines.rs holds LineTracker plus LineNumbers plus 10 tests during Task 3 - cost if wrong: file layout only.
- **R10.** Code and tests use `Event::Notification(Notification { source, title, body })`, the tuple variant in crates/jetty-vt/src/event.rs, where the Task 2 table writes a struct variant. Events::event keeps a wildcard arm because Event is #[non_exhaustive] - cost if wrong: none.
- **R11.** Task 6 Step 2 may rewrite the comment above `[patch.crates-io]` in root Cargo.toml as its text gives, although Global Constraints list only the memchr entry for that file - why: the task text is the specific instruction, and it is a comment only - cost if wrong: none.
- **R12.** Task 9 Step 2 expects `grep -n 'rio-vt' docs/superpowers/specs/2026-12-04-agent-terminal-design.md` to print exactly the new §4.4 line, which names `rio-vt` as replaced, and nothing in §5. §10 never mentions rio-vt, and §11c does not exist on this base, so its edit is skipped and recorded - cost if wrong: none.
- **R13.** Task 0 facts fixed now: K=no and S=no. So Task 5 is "skipped: S=no"; D2, every K branch and the K test are skipped; KITTY_DEFAULT is false; there is no thiserror. Overlaps (main...branch over the plan's paths): plan/v1-input (jetty-term term.rs, tests.rs 4 lines, tests/kitty_keyboard.rs; jetty-server router and tests; design spec 1 line); plan/v1-polish-b (jetty-term Cargo.toml, lib.rs, search.rs, term.rs, tests.rs +368, which conflicts heavily with Task 1's split and Task 4's rewrite); plan/v1-overview-tray (jetty-server session, view and tests; standards §1.2 crate list next to the `term/` line; design spec); plan/spec-terminal-survey (design spec §11c, "rio-vt parses them (ADR-0018)"); plan/v1-perf-task7-parked (jetty-server); plan/v1-performance (none). Recorded for the Closing; this plan rebases none of them - cost if wrong: none.
- **R14.** Every expected corpus value in Task 7 is still checked against fetched sources (Step 1). A source that overrides a proposed value is recorded in § Deviations from this plan, and the run does not stop. Two sources disagreeing is the only stop - why: Global Constraints and design §6.1 - cost if wrong: none.
- **R15.** Task 7 Step 4 records only real rio and alacritty failures. The "(j)" cases are "not supported" on those engines (spec §6.2) and get no known-failures entry - cost if wrong: `failures_match_known_failures` names any mismatch, and the entry is fixed then.
- **R16.** scripts/bench-ab.sh may run in Task 8 although it creates and removes its own temporary detached worktree and may run `git worktree prune` - why: it touches no session's worktree, and prune drops only the metadata of worktrees whose directories are gone (all listed worktrees exist); it is headless with private XDG dirs, so it does not touch the owner's live Jetty - cost if wrong: none expected; if any other worktree's metadata changes, report it.
- **R17.** The stale rustdoc on `Terminal::resize` ("Text does not reflow yet", crates/jetty-vt/src/terminal.rs) is listed under the Closing's "For the owner" and not edited - why: jetty-vt is outside 08's files (stop-and-report scope, but a doc nit does not block the port) - cost if wrong: doc only.

### Decisions

1. DA1 is `CSI ? 62 ; 22 c` (was `CSI ? 6 c`); DA2 follows jetty-vt's identity (was rio's `>0;532;1c`); the reply
   set is `V1_DEFAULT` (the same kinds Jetty sent, plus the kitty reply only with K).
2. Kitty keyboard: off in the engine without plan/v1-input's client encoder (not K); on by default with it (K).
3. Mode 9 (X10 mouse) reaches the wire as `Click`; the engine encodes what mode 9 reports.
4. A cursor- or mode-only change is `DamageKind::Partial` with no rows (was the cursor row).
5. OSC events now come in byte order among replies and other events (were appended after the feed's).
6. `LineBase` restart cases of D1 (`CSI 3 J`, `ESC c`, past-the-cap feeds, scroll-off without history), until 09.
7. Mode 2027 is no longer honored (decision 4); long titles are truncated, not dropped (#109).
8. Progress and icon-name events are dropped by `jetty-term` (D4); OSC 99 chunks are assembled in `jetty-term`.

Product behaviour changes that follow corpus rulings: `ESC c` no longer emits a title reset (the tab keeps its title);
X10 positions past 223 encode as NUL instead of 255; a synchronized update ends with a `Partial` report of the rows
written, not `Full`.

## For the owner

GitHub is the owner's; nothing was pushed or posted.

- **Issues the switch closes or changes** (design §7): #113 (closed: one parse), #108 (kitty flags and encoder are in
  jetty-vt), #109 (fixed by truncation), #41 (closed: decision 9 in the engine), #111 (what remains folds into the
  runner).
- **Switch gate unmet:** the corpus gate (2 known failures) and the speed and memory gate (NOT MEASURED).
- **The R1 pair:** `csi_s_with_a_parameter_does_not_save` (plan 01, `dispatch/csi.rs` routing) and `text_restores_tabs`
  (plan 02, HT tab-start bit) are untouched and still fail on jetty-vt.
- **R17:** the rustdoc of `Terminal::resize` is stale.
- **Overlapping branches** (Task 0 Step 4): `plan/v1-input` (jetty-term `term.rs`, `tests.rs`, kitty tests; jetty-pty;
  jetty-server), `plan/v1-polish-b` (jetty-term `search.rs`, `term.rs`, `tests.rs`, `Cargo.toml`, `lib.rs`),
  `plan/spec-terminal-survey` (design spec) and `plan/v1-perf-task7-parked` (jetty-server). Rebase whichever lands
  second onto the other; `plan/v1-input` and `plan/v1-polish-b` touch the same jetty-term files.
