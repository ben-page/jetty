# jetty-vt 02, Grid operations: cursor, scrolling, erase, edit, tabs, charsets, SGR and style storage. Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** fill every routed body plan 01 left to plan 02 (cursor motion and save, origin mode, margins, IND/NEL/RI,
SU/SD, erase, insert and delete, insert mode, REP, DECALN, tab stops, charsets, SGR) and replace the style table with
storage that has no 16-bit cap and stays bounded, so every v1 inventory row 02 owns has a passing conformance case on
`jetty-vt`.

**Architecture:**
- Behavior lives in `ops/` (one module per family, functions with 01's handler shapes); the state each family owns
  lives in `state/tabs.rs` and `state/charset.rs`; storage stays behind `grid` primitives (`Grid::scroll_up`,
  `Row::fill`, `Row::insert_cells`, ...), which 02 calls and never edits. 02 edits no routing table.
- Every blank an operation writes is `Screen::blank()` (the pen's background only: background color erase). Every
  edit that can cut a wide pair repairs it at both ends with `Grid::clear_wide_pair` before touching cells.
- Styles: one terminal-wide interning table (`u32` ids, deduplicated through a `BTreeMap`), reclaimed by a
  mark-and-sweep collection that `ops::sgr` runs when the table has grown past twice its live size (floor 65,536).
  Roots are every cell of both screens (grid and history), both cursors' pens and both saved cursors.
- The conformance cases come first (Task 1, recorded as `jetty-vt` known failures); each implementation task then
  deletes the entries it makes pass.

**Tech Stack:** Rust 1.100, edition 2024; no new dependency (`thiserror`, `unicode-width` from plan 01). `vt-diff`
corpus TOML.

**Spec:** [the jetty-vt design](../specs/2026-12-07-jetty-vt-engine-design.md) (binding; §5.5 styles, §6.1 rulings),
[the inventory](../specs/2026-12-07-vt-engine-inventory.md) (rows by exact Key cell),
[the roadmap](2026-12-08-jetty-vt-roadmap.md) (row 02 of § Ownership is this plan's scope; § Contracts binds),
[plan 01](2026-12-08-jetty-vt-01-foundation.md) (§ Interfaces for later plans, § The routing tables, § The case
format: every name below is 01's), [standards](../../engineering/standards.md).

## Global Constraints

- Worktree: the run creates `/home/ben-page/Solutions/jetty-vt-02` on branch `plan/vt-02` from `plan/vt-plans`.
  Work only there. Never push, never touch `main` or any other worktree, never land; the owner reviews.
- Scope: the engine modules of roadmap row 02 only: `crates/jetty-vt/src/ops/{cursor,scroll,erase,edit,tabs,charset,sgr}.rs`,
  `src/state/{tabs,charset}.rs`, the `Styles` storage in `src/grid/style.rs` (not its value types); plus
  `crates/jetty-vt/tests/ops/*` (new), `tools/vt-diff/corpus/02-*.toml` (new), `corpus/known-failures.toml`,
  `corpus/uncovered.txt`, and a section of `docs/engineering/jetty-vt.md`. Any other file needs a change: stop and
  report (§ Deviations from plan 01's interfaces lists the known ones; none of them is edited by this plan).
- Contracts: every signature in plan 01 § Interfaces and § The routing tables is used exactly. A consumed signature
  that is missing or different after plan 01 landed: stop and report; never adapt 01's files.
- Pure crate (design §3.2): no I/O, clocks, threads, OS calls, no `RandomState`; `#![forbid(unsafe_code)]`; workspace
  lints; rustdoc on public items. No allocation per byte or cell in any operation: rows are changed through `Row` and
  `Grid` primitives, which reuse buffers. The style collection allocates only its reused mark buffer.
- Arithmetic: rows and columns are `u16`, counts come from `Params` (at most 65,535). Clamp every count to the cells
  or rows it can affect before using it; add in `u32` or with `saturating_*`; never index past a row. A 1x1 terminal
  and a count of 65,535 must not panic.
- API surface: everything new is `pub(crate)` or private. The only public change is rustdoc on `StyleId` and `Styles`
  (ids of styles no cell uses are reused after a collection). `#[must_use]` on functions that return a value without
  side effects (`TabStops::next`, `TabStops::previous`).
- Idiomatic Rust (standards §2): no `unwrap`/`expect` outside tests (a documented invariant uses a total form);
  enums over flags; iterators where clearer; one responsibility per module; a file past ~400 lines is split by
  responsibility into a private submodule declared from the file this plan owns.
- Comments only for what code cannot say (a ruling's source in one line, a non-obvious invariant). Rationale and the
  rules below go in `docs/engineering/jetty-vt.md` (Task 11).
- Every corpus expected value is a ruling (design §6.1): fetch the primary source (never quote from memory), quote
  the deciding sentence, one source per `sources` entry, `principle` 1-5. Never set a value from rio-vt or alacritty
  output. If a source contradicts the value proposed here, follow the source, change the code and its unit test to
  match, and record it under "Deviations from this plan". If two sources contradict each other, stop and report.
- TDD: every new test is seen failing once before it passes. Gate before every code commit: `scripts/check.sh`,
  reporting "Passed: N, Failed: 0" (sum the `test result:` lines). Conventional Commits scoped `jetty-vt`, `vt-diff`
  or `docs(jetty-vt)`; author `Ben Page <744035+ben-page@users.noreply.github.com>` (configured; never write git
  config; check `git log -1 --format='%an <%ae>'` after the first commit); stage by path, never `git add -A` or `.`,
  never `git stash`. Every commit message ends with a blank line and
  `Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm` (use a second `-m`).

## Review Focus

1. **A truecolor gradient past 65,536 styles** (lolcat, a gradient prompt): every visible cell keeps its color,
   styles held only by scrollback or a saved cursor survive a collection, and the table stays bounded. Task 4
   `gradient_keeps_every_visible_color`, `scrollback_styles_survive_a_collection`,
   `a_saved_pen_survives_a_collection`.
2. **A wide character cut by an edit** (ICH, DCH, ECH, EL, insert-mode printing) at either end of the affected span:
   no orphan head or spacer remains. Task 9 `erase_repairs_wide_pairs_at_both_ends`, Task 10
   `ich_and_dch_repair_wide_pairs`, `insert_mode_repairs_a_wide_char_pushed_off`.
3. **The cursor outside the scroll region** (above, below): IL/DL do nothing, LF and CUD stop at the last row, CUU
   stops at row 0, RI moves up without scrolling. Task 2 `motion_outside_the_region`, Task 8
   `index_and_reverse_index_outside_the_region`, Task 10 `il_dl_outside_the_region_do_nothing`.
4. **A pending wrap followed by each 02 operation**: exactly the xterm-sourced set clears it (§ Pending-wrap rule).
   One test per task named `*_pending_wrap`.
5. **Huge counts and a 1x1 terminal** (`CSI 65535 A`…`L`, `@`, `P`, `X`, `S`, `b`, `I`, `Z`; `CSI 65535;65535 H`): no
   panic, no overflow, bounded work. One test per task named `huge_counts_*`.

---

## Rules this plan implements (decided here; each corpus case quotes its source)

### Pending-wrap rule (xterm `ResetWrap` call sites, fe8ad11)

| Clears the pending wrap | Keeps it |
|---|---|
| CUU, CUD, VPR, CUF, HPR, CUB, CNL, CPL, CHA, HPA, VPA, CUP, HVP (`CursorSet`, `CursorUp/Down/Forward/Back`); DECSTBM when accepted; DECOM set/reset; IND, NEL, RI (`CursorDown`/`CursorUp` inside `xtermIndex`/`RevIndex`); ICH, DCH (`InsertChar`, `DeleteChar`); IL, DL when the cursor is inside the region; ED 0, EL 0, ECH (`ClearBelow`, `ClearRight`); DECALN; CBT (ruling below) | HT, CHT (`TabToNextStop` never resets it); ED 1, EL 1, EL 2; SU, SD; SGR; HTS, TBC; SO, SI, designate; DECSC; IL, DL outside the region. DECRC and SCORC restore the saved flag. |

CBT clears it although xterm's `TabToPrevStop` does not (principle 3: a pending wrap left on a column other than the
last makes the next print wrap from mid-line, a defect).

### Wraps flag

An erase that blanks a row's last column clears the row's soft wrap (`Row::set_wraps(false)`): ED 0 (cursor row and
below), ED 1 (rows above the cursor; the cursor row only if the cursor is on the last column), EL 0, EL 2, ECH reaching
the last column. xterm's `ClearRight` clears it on every ECH; Jetty clears it only when the last column is erased
(principle 3: a partial erase does not end the line's text). No erase or edit changes a row's shell marks.

### Other rulings for the owner (proposals; Task 1 checks them against sources)

- VPR (`CSI e`) passes the bottom margin and stops at the last line (VT510 VPR; xterm `CASE_VPR` uses `CursorSet`);
  CUD stops at the bottom margin.
- IL and DL move the cursor to column 0 (xterm `InsertLine`/`DeleteLine` `set_cur_col(ScrnLeftMargin)`); outside the
  region they do nothing.
- DL at row 0 of a full-screen region pushes the deleted rows into scrollback, because 01's `Grid::scroll_up` does
  that for every whole-grid region; xterm does the same with its scrollbar on (`DeleteLine(..., True)`,
  `scroll_all_lines`). See deviation D2.
- REP repeats the last printed graphic character only if nothing but printing came between (xterm resets `lastchar`
  whenever the parser returns to ground without printing, REP included); its count needs no cap beyond the 65,535
  parameter maximum.
- DECALN also resets SGR (xterm `resetRendition`) and origin mode, besides the margins and the home position.
- DECRC with nothing saved: home, origin mode off, default pen, all four sets ASCII and GL = G0 (VT510 DECRC).
- DECSC saves GL (xterm `CursorSave2` saves `curgl`); the inventory note "GL is not saved by DECSC (both)" describes
  rio and alacritty.
- `CSI s` and `CSI u` act only with no parameters (xterm `only_default()`).
- Tab stops follow xterm's fixed tab array: TBC 3 clears every stop, including columns a later grow adds; shrinking
  keeps stops beyond the width; columns never tracked before get stops every 8 unless TBC 3 ran. Column 0 never
  holds a stop (xterm `OkTAB`). See D3.
- HT at the last column with a pending wrap stays there with the wrap pending (xterm), so the next print wraps.
- DEC Special Graphics: 0x60-0x7E map as xterm `dec2ucs`; 0x5F maps to U+0020 (VT100 User Guide Table 3-9 "Blank").
- SGR: `4:0`-`4:5` per the kitty underline spec; `4:6` and above leave the underline unchanged; `5` slow and `6`
  rapid blink are stored apart (xterm folds them, principle 3); `38`/`48`/`58` accept `;5;n`, `:5:n`, `;2;r;g;b`,
  `:2:r:g:b`, `:2:cs:r:g:b` (and `:2::r:g:b`), and xterm's mixed `38;5:n`, `38;2:r:g:b`; an index above 255 or a
  component above 255 is ignored; colon forms with codes 0, 1, 3, 4 are one parameter and ignored; semicolon forms with
  a code other than 2 or 5 consume only the code (xterm `extended_colors_limit`); a sub-parameter on any other code
  ignores that parameter.
- Style ids of styles no cell uses are reused after a collection (D4).

---

## Deviations from plan 01's interfaces (for the owner; none is edited by this plan)

- **D1. CUD and VPR** (resolved in plan 01 by the cross-plan check): VPR passes the bottom margin and CUD does not, so
  01's CSI table routes `e` to its own `ops::cursor::row_relative`; `down` is CUD only.
- **D2. No scroll primitive without history.** `Grid::scroll_up` pushes rows into history whenever the region is the
  whole grid, so DL at row 0 with full margins saves the deleted rows. Kept as a ruling (above). If the owner rules
  that DL never saves, `grid/mod.rs` (01) needs `scroll_up` with an explicit history choice.
- **D3. `TabStops::resize` semantics** change from "keeps old, new every 8" to xterm's fixed-array behavior (above).
  Same signature, in 02's file; noted because 01's doc comment states the old semantics.
- **D4. Style ids are reused after a collection.** An embedder must not keep a `StyleId` across feeds (rustdoc on
  `StyleId` and `Styles`). Every `StyleId` held outside a `Screen`'s grid, cursor or saved cursor must be added to the
  roots in `ops::sgr::collect_styles` (plan 04's mode 1049 calls `ops::cursor::save_cursor`, so it adds none today).
- **D5. Clearing attribute bits** (resolved in plan 01): `flags!` gives `difference`, so `ops::sgr` clears bits with
  `attrs.difference(off)` and needs no helper of its own.
- **D6. Tab restoration in copy** (resolved in plan 01): the inventory keeps "store `\t` in a blank start cell so copy
  keeps tabs", and plan 06's "Text extraction" row says "tabs restored". 01's `Cell` has a tab-start bit
  (`is_tab_start`, `with_tab_start`; any write clears it); 02's HT sets it on the cell the cursor leaves when that cell
  is blank (Task 5), and writes nothing else. The char stays `' '`, so workaround 8 holds.
- **Stated by plan 01 (stop if false):** `Cursor`, `SavedCursor`, `Charsets` and `Charset` derive `Clone, Copy`;
  `Grid::clear_wide_pair` does nothing on a cell that is not half of a wide pair; `ops::print::print_ascii` sets
  `State::last_printed` to the run's last byte (Task 10 tests it).

---

## File map

| File | Task | Responsibility |
|---|---|---|
| `tools/vt-diff/corpus/02-{esc,cursor,tabs,erase,edit,scroll,sgr,modes}.toml` | 1 | the cases of § Cases |
| `tools/vt-diff/corpus/known-failures.toml`, `uncovered.txt` | 1-10 | ratchets |
| `crates/jetty-vt/tests/ops/{main,common}.rs` | 2 | one integration-test crate for 02, shared helpers |
| `src/ops/cursor.rs`, `src/ops/scroll.rs` (`set_margins` only), `tests/ops/cursor.rs` | 2 | cursor motion, origin mode, margins, `go_to` |
| `src/ops/sgr.rs`, `tests/ops/sgr.rs` | 3 | SGR parsing, the pen and the erase style |
| `src/grid/style.rs` (`Styles` storage), `src/ops/sgr.rs` (`collect_styles`), `tests/ops/styles.rs` | 4 | style storage and collection |
| `src/state/tabs.rs`, `src/ops/tabs.rs`, `tests/ops/tabs.rs` | 5 | tab stops; HT, CHT, CBT, HTS, TBC |
| `src/state/charset.rs`, `src/ops/charset.rs`, `tests/ops/charset.rs` | 6 | G0-G3, GL, DEC Special Graphics; SO, SI, SCS |
| `src/ops/cursor.rs` (save/restore), `tests/ops/save.rs` | 7 | DECSC, DECRC, SCOSC, SCORC |
| `src/ops/scroll.rs`, `tests/ops/scroll.rs` | 8 | IND, NEL, RI, SU, SD |
| `src/ops/erase.rs`, `tests/ops/erase.rs` | 9 | ED 0/1, EL, ECH |
| `src/ops/edit.rs`, `tests/ops/edit.rs` | 10 | ICH, DCH, IL, DL, insert mode, REP, `note_control`, DECALN |
| `docs/engineering/jetty-vt.md` | 11 | the 02 section |

---

### Task 0: Pre-flight

- [ ] **Step 1: Check the worktree and plan 01.** In `/home/ben-page/Solutions/jetty-vt-02`: `git status` clean,
  branch `plan/vt-02`; `git log --oneline -15` shows plan 01's commits (`feat(jetty-vt): Terminal, the routing tables
  and contract stubs for plans 02-06` among them). If plan 01 has not landed on this branch: stop and report.
- [ ] **Step 2: Check every consumed signature** by reading the files (not by memory): `ops/mod.rs` (`Ctx`, `screen`),
  `parser/mod.rs` and `parser/params.rs` (`Sequence`, `Params::{len, is_empty, get, value, value_or, iter}`),
  `state/mod.rs` (`State` fields `screens`, `modes`, `styles`, `last_printed`), `state/screen.rs` (`Screen` fields
  `grid`, `cursor`, `saved`, `margins`, `tabs`, `charsets`; `Cursor { row, col, pending_wrap, pen, erase }`;
  `Margins { top, bottom }` and `region`; `SavedCursor { cursor, charsets, origin }`; `blank`, `carriage_return`,
  `linefeed`), `state/screens.rs` (`active_mut`, `get`), `grid/mod.rs` (`row_mut`, `rows`, `history`, `size`,
  `clear_wide_pair`, `scroll_up`, `scroll_down`), `grid/row.rs` (`cells`, `fill`, `insert_cells`, `delete_cells`,
  `set_wraps`), `grid/cell.rs` (`Cell::{new, kind, style}`), `grid/style.rs`, `state/modes.rs` (`Modes::{dec, ansi,
  set_dec}`), `width.rs`, `ops/print.rs` (`print`), `dispatch/{esc,csi,control,modes}.rs` (the 02 rows route to the
  names of plan 01 § The routing tables), and the 02 stubs (`Body: plan 02.`). Any difference from plan 01 §
  Interfaces, and the four assumptions at the end of § Deviations: stop and report with the file and line.
- [ ] **Step 3: Baseline.** `cargo test -p jetty-vt` and `cargo test -p vt-diff` (name both counts);
  `cargo run -p vt-diff -- conformance | tail -1` (record the summary); `grep -c '^\[\[failure\]\]'
  tools/vt-diff/corpus/known-failures.toml`; `grep -B1 -A2 'plan 02' tools/vt-diff/corpus/known-failures.toml` (01's
  hand-offs: expected `cup_overwrite`, `ed1_cursor_row1_clears_row0`, `dch_past_right_edge`, `cuu_stops_at_top_margin`,
  `sgr21_double_underline`); `wc -l < tools/vt-diff/corpus/uncovered.txt` (call it U; 148 if 01 matched its plan).

### Task 1: Conformance cases for every 02 row, recorded as known failures

**Files:** create `tools/vt-diff/corpus/02-esc.toml`, `02-cursor.toml`, `02-tabs.toml`, `02-erase.toml`,
`02-edit.toml`, `02-scroll.toml`, `02-sgr.toml`, `02-modes.toml`; modify `corpus/known-failures.toml`,
`corpus/uncovered.txt`.

**Interfaces:** Consumes 01's case format (plan 01 § The case format). Produces the case names of § Cases; Tasks 2-10
delete their `jetty-vt` entries.

#### Covers legend (paste the right-hand side verbatim into `covers`; it is the inventory's Key cell)

```text
E7  = `ESC 7`                          E8  = `ESC 8`                       EA  = `ESC # 8`
ED  = `ESC D`                          EE  = `ESC E`                       EH  = `ESC H`
EM  = `ESC M`                          EK  = `ESC =` · `ESC >`             ES  = `ESC \`
EB  = `ESC ( B` · `) B` · `* B` · `+ B`                                    E0  = `ESC ( 0` · `) 0` · `* 0` · `+ 0`
EF  = `ESC SP F`                       EX  = `ESC ESC`
EI  = `ESC [` · `ESC ]` · `ESC P` · `ESC _` · `ESC ^` · `ESC X`
C@  = `CSI Ps @`                       CA  = `CSI Ps A`                    CB  = `CSI Ps B` · `CSI Ps e`
CC  = `CSI Ps C` · `CSI Ps a`          CD  = `CSI Ps D`                    CE  = `CSI Ps E` · `CSI Ps F`
CG  = `CSI Ps G` · ``CSI Ps ` ``       Cd  = `CSI Ps d`                    CH  = `CSI Ps ; Ps H` · `CSI Ps ; Ps f`
CI  = `CSI Ps I` · `CSI Ps Z`          J0  = `CSI 0 J`                     K0  = `CSI 0 K`
K1  = `CSI 1 K` · `CSI 2 K`            CL  = `CSI Ps L`                    CM  = `CSI Ps M`
CP  = `CSI Ps P`                       CS  = `CSI Ps S`                    CT  = `CSI Ps T`
CX  = `CSI Ps X`                       Cb  = `CSI Ps b`                    Cg  = `CSI 0 g` · `CSI 3 g`
Ch  = `CSI Pm h` · `CSI Pm l`          Cq  = `CSI ? Pm h` · `CSI ? Pm l`   Cm  = `CSI Pm m`
Cr  = `CSI Pt ; Pb r`                  Cs  = `CSI s`                       Cu  = `CSI u`
S0  = `SGR` · `SGR 0`                  S1  = `SGR 1` · `SGR 2` · `SGR 3`   S4  = `SGR 4` · `SGR 4:0` · `SGR 4:1`
S42 = `SGR 4:2` · `4:3` · `4:4` · `4:5`                                    S5  = `SGR 5` · `SGR 6`
S7  = `SGR 7` · `SGR 8` · `SGR 9`      S22 = `SGR 22` · `23` · `24` · `25` · `27` · `28` · `29`
S30 = `SGR 30`-`37` · `90`-`97` · `39`                                     S40 = `SGR 40`-`47` · `100`-`107` · `49`
S38 = `SGR 38;5;n` · `38:5:n` · `48;5;n` · `48:5:n`
S382= `SGR 38;2;r;g;b` · `38:2:cs:r:g:b` · `38:2::r:g:b` · `38:2:r:g:b` (and 48)
S380= `SGR 38:0` · `38:1` · `38:3` · `38:4` (and 48)                      S58 = `SGR 58` (`;5`, `:5`, `;2`, `:2` forms) · `SGR 59`
SSP = Sub-parameters on other codes (`1:2`, `3:1`)
HT  = `HT`                             SO  = `SO` · `SI`                   LF  = `LF` · `VT` · `FF`
M4  = `SM 4`                           M20 = `SM 20`                       D6  = `DECSET 6`
BI  = Insert mode printing             BC  = Character sets                BT  = Tab stops
BR  = Scroll region (top/bottom)       BB  = Background color erase        BS  = DECSC contents
PW  = Pending wrap                     OW  = Overwriting half a wide char  DT  = Damage tracking
```

#### Sources legend (fetch each; quote the deciding sentence; xterm source at ThomasDickey/xterm-snapshots fe8ad11)

```text
V:<NAME>  VT510 RM page https://vt100.net/docs/vt510-rm/<NAME>.html (CUD, CUB, CUF, CNL, CPL, CHA, HPA, HPR, VPA, VPR,
          CUP, HVP, CHT, CBT, HTS, TBC, ICH, DCH, IL, DL, ECH, ED, EL, IND, NEL, DECSTBM, DECOM, DECSC, DECRC,
          DECALN, IRM, LNM, SCOSC, SCORC, SCS, DECKPAM, DECKPNM, SGR)
U         VT100 User Guide ch. 3 https://vt100.net/docs/vt100-ug/chapter3.html (RI, HT, SO/SI, Table 3-9 Special
          Graphics, SCS)
X         xterm ctlseqs https://invisible-island.net/xterm/ctlseqs/ctlseqs.html (the sequence's own line)
x:cur     xterm cursor.c: CursorSet, CursorUp, CursorDown, CursorForward, CursorBack, CursorNextLine,
          CursorPrevLine, xtermIndex, RevIndex, CursorSave2, CursorRestoreFlags (and its DECSC comment block)
x:tabs    xterm tabs.c: TabReset, TabNext, TabToNextStop, TabToPrevStop, TabZonk; ptyx.h OkTAB, MAX_TABS
x:util    xterm util.c: InsertLine, DeleteLine, InsertChar, DeleteChar, ClearRight, ClearLeft, ClearLine,
          ClearBelow, ClearAbove, xtermScroll, RevScroll
x:cp      xterm charproc.c: the CASE_* handler named in the case (CASE_DECSTBM, CASE_DECALN, CASE_ANSI_SC,
          CASE_ANSI_RC, CASE_REP and the `sp->lastchar = thischar` reset at the end of doparse, CASE_SGR,
          parse_extended_colors, extended_colors_limit, CASE_VPR, CASE_TAB, CASE_SO, CASE_SI, CASE_SCS*)
x:cs      xterm charsets.c (nrc_DEC_Spec_Graphic) and fontutils.c dec2ucs
x:ti      xterm's terminfo source (file `terminfo` in the xterm tarball): `bce` in xterm-256color / xterm-new
E         ECMA-48 5th ed. (8.3.103 REP, 8.3.117 SGR, 8.3.125 SM, 8.3.106 RM, 8.3.143 ST)
K         kitty underline spec https://sw.kovidgoyal.net/kitty/underlines/
W         Paul Williams, DEC ANSI parser https://vt100.net/emu/dec_ansi_parser (escape state, "anywhere" ESC)
D         the jetty-vt design §5.4 (damage), principle 4
```

#### Cases

`(j)` marks a case only `jetty-vt` can express. "After" is the task after which the case passes on `jetty-vt`
("pre": it already passes; Step 4 shows it failing once another way). Rows are `""` when blank; `N×x` means N copies.

| # | File | Name | Size | Bytes (steps) | Expect | Covers | P | Sources | After |
|---|---|---|---|---|---|---|---|---|---|
| 1 | esc | `decsc_decrc_restore_position_and_sgr` | 10x3 | `\e[2;3H\e[1m\e7\e[m\e[3;5HX\e8Y` | screen `["","  Y","    X"]`, cursor (1,3), cells (1,2) `Y` attrs `["bold"]`, (2,4) `X` attrs `[]` | E7, E8, BS | 2 | V:DECSC, V:DECRC, x:cur | 7 |
| 2 | esc | `decsc_saves_origin_mode` | 10x5 | `\e[2;4r\e[?6h\e7\e[?6l\e8\e[HX` | screen `["","X","","",""]`, cursor (1,1) | E7, BS | 2 | V:DECSC, x:cur | 7 |
| 3 | esc | `decsc_saves_pending_wrap` | 5x2 | `abcde\e7\e[1;1HY\e8X` | screen `["Ybcde","X"]`, cursor (1,1), wrapped `[0]` | BS, PW | 1 | x:cur (CursorSave2 `wrap_flag`, the wraptest quote) | 7 |
| 4 | esc | `decsc_saves_charsets` | 10x1 | `\e(0\e7\e(Bq\e8q` | screen `["─"]`, cursor (0,1) | E8, BS, BC | 2 | V:DECSC, x:cur | 7 |
| 5 | esc | `decsc_saves_gl` | 10x1 | `\e)0\x0e\e7\x0fq\e8q` | screen `["─"]`, cursor (0,1) | BS, SO | 2 | V:DECSC, x:cur (`sc->curgl`) | 7 |
| 6 | esc | `decrc_without_save_homes_and_resets` | 10x3 | `ab\e[1m\e(0\e[2;5H\e8qX` | screen `["qX","",""]`, cursor (0,2), cells (0,0) `q` attrs `[]` | E8 | 2 | V:DECRC, x:cur | 7 |
| 7 | esc | `decaln_fills_resets_margins_and_homes` | 3x3 | `\e[2;3r\e[2;2H\e[1m\e#8X\e[3;1H\nY` | screen `["EEE","EEE","Y"]`, scrollback `["XEE"]`, cursor (2,1), cells (2,0) `Y` attrs `[]` | EA | 2 | V:DECALN, x:cp CASE_DECALN | 10 |
| 8 | esc | `ind_scrolls_at_the_bottom_margin` | 5x3 | `\e[1;2ra\eD\eDb` | screen `[""," b",""]`, scrollback `[]`, cursor (1,2) | ED, BR | 2 | V:IND, x:cur xtermIndex | 8 |
| 9 | esc | `nel_returns_and_scrolls` | 5x2 | `ab\eEc\eEd` | screen `["c","d"]`, scrollback `["ab"]`, cursor (1,1) | EE | 2 | V:NEL, x:cp CASE_NEL | 8 |
| 10 | esc | `ri_scrolls_down_at_the_top_margin` | 5x3 | `a\r\nb\e[1;1H\eMc` | screen `["c","a","b"]`, scrollback `[]`, cursor (0,1) | EM | 2 | U (RI), x:cur RevIndex | 8 |
| 11 | esc | `ri_in_a_region` | 5x4 | `a\r\nb\r\nc\r\nd\e[2;3r\e[2;1H\eMX` | screen `["a","X","b","d"]`, cursor (1,1) | EM, BR | 2 | U (RI), x:cur RevIndex | 8 |
| 12 | esc | `hts_sets_a_stop` | 20x1 | `\e[3g\e[5G\eH\r\tX` | screen `["    X"]`, cursor (0,5) | EH, Cg, HT | 2 | V:HTS, V:TBC, x:tabs | 5 |
| 13 | esc | `deckpam_sets_application_keypad` (j) | 5x1 | `\e=` | modes set `["keypad"]` | EK | 2 | V:DECKPAM, X | pre |
| 14 | esc | `deckpnm_resets_numeric_keypad` (j) | 5x1 | `\e=\e>` | modes reset `["keypad"]` | EK | 2 | V:DECKPNM, X | pre |
| 15 | esc | `st_outside_a_string_is_a_no_op` | 5x1 | `a\e\\b` | screen `["ab"]`, cursor (0,2), output `[]` | ES | 2 | E 8.3.143, X | pre |
| 16 | esc | `dec_graphics_into_g0` | 10x1 | `\e(0lqkx\e(Bq` | screen `["┌─┐│q"]`, cursor (0,5) | E0, EB, BC | 2 | U Table 3-9, V:SCS, x:cs | 6 |
| 17 | esc | `dec_graphics_into_g1_with_so_si` | 10x1 | `\e*0\e+0q\e)0q\x0eq\x0fq` | screen `["qq─q"]`, cursor (0,4) | E0, SO, BC | 2 | U (SO/SI, SCS), x:cp CASE_SO/CASE_SI | 6 |
| 18 | esc | `ascii_into_g1` | 10x1 | `\e)0\x0eq\e)Bq` | screen `["─q"]`, cursor (0,2) | EB, SO | 2 | V:SCS, x:cs | 6 |
| 19 | esc | `s7c1t_is_accepted` | 5x1 | `a\e Fb` | screen `["ab"]`, output `[]` | EF | 2 | X (S7C1T) | pre |
| 20 | esc | `introducers_start_their_sequences` | 10x1 | `\e[1mA\e[m\e]5555;x\x07\eP$z\e\\\e_x\e\\\e^y\e\\\eXz\e\\B` | screen `["AB"]`, cursor (0,2), cells (0,0) attrs `["bold"]`, (0,1) attrs `[]`, output `[]` | EI | 2 | E (CSI, OSC, DCS, APC, PM, SOS), W | 3 |
| 21 | esc | `esc_esc_restarts_the_escape` | 10x1 | `\e\e[1mA` | screen `["A"]`, cells (0,0) attrs `["bold"]` | EX | 2 | W | 3 |
| 22 | cursor | `cud_stops_at_the_bottom_margin` | 10x6 | `\e[2;4r\e[2;1H\e[9BX` | screen `["","","","X","",""]`, cursor (3,1) | CB, BR | 2 | V:CUD, x:cur CursorDown | 2 |
| 23 | cursor | `cud_below_the_bottom_margin_stops_at_the_last_line` | 10x6 | `\e[2;3r\e[5;1H\e[9BX` | screen `["","","","","","X"]`, cursor (5,1) | CB | 2 | V:CUD | 2 |
| 24 | cursor | `vpr_passes_the_bottom_margin` | 10x6 | `\e[2;3r\e[2;1H\e[9eX` | screen `["","","","","","X"]`, cursor (5,1) | CB | 2 | V:VPR, x:cp CASE_VPR | 2 |
| 25 | cursor | `cuf_stops_at_the_last_column` | 5x1 | `ab\e[9CX` | screen `["ab  X"]`, cursor (0,4), pending_wrap true | CC | 2 | X, x:cur CursorForward | 2 |
| 26 | cursor | `cuf_clears_pending_wrap` | 5x2 | `abcde\e[CX` | screen `["abcdX",""]`, cursor (0,4) | CC, PW | 1 | x:cur CursorForward | 2 |
| 27 | cursor | `cuf_and_hpr_move_right` | 10x1 | `ab\e[2CX\e[2aY` | screen `["ab  X  Y"]`, cursor (0,8) | CC | 2 | V:HPR, X | 2 |
| 28 | cursor | `cub_stops_at_column_zero` | 5x1 | `abc\e[9DX` | screen `["Xbc"]`, cursor (0,1) | CD | 2 | X, x:cur CursorBack | 2 |
| 29 | cursor | `cub_clears_pending_wrap` | 5x2 | `abcde\e[DX` | screen `["abcXe",""]`, cursor (0,4), pending_wrap false | CD, PW | 1 | x:cur CursorBack | 2 |
| 30 | cursor | `cnl_cpl_go_to_column_zero` | 10x4 | `ab\e[2Ec\e[Fd` | screen `["ab","d","c",""]`, cursor (1,1) | CE | 2 | V:CNL, V:CPL | 2 |
| 31 | cursor | `cnl_stops_at_the_bottom_margin` | 10x5 | `\e[1;3r\e[9EX` | screen `["","","X","",""]`, cursor (2,1) | CE, BR | 1 | x:cur CursorNextLine | 2 |
| 32 | cursor | `cha_hpa_set_the_column` | 10x1 | ``abcdef\e[3GX\e[8`Y`` | screen `["abXdef Y"]`, cursor (0,8) | CG | 2 | V:CHA, V:HPA | 2 |
| 33 | cursor | `cha_clamps_to_the_last_column` | 5x1 | `\e[99GX` | screen `["    X"]`, cursor (0,4), pending_wrap true | CG | 2 | V:HPA | 2 |
| 34 | cursor | `vpa_keeps_the_column` | 10x4 | `abc\e[3dX` | screen `["abc","","   X",""]`, cursor (2,4) | Cd | 2 | V:VPA | 2 |
| 35 | cursor | `vpa_is_origin_relative` | 10x5 | `\e[2;4r\e[?6h\e[2dX` | screen `["","","X","",""]`, cursor (2,1) | Cd, D6 | 2 | V:DECOM, x:cp CASE_VPA | 2 |
| 36 | cursor | `cup_is_origin_relative_and_clamped` | 10x5 | `\e[2;4r\e[?6h\e[9;9HX` | screen `["","","","        X",""]`, cursor (3,9) | CH, D6 | 2 | V:HVP, V:DECOM, x:cur CursorSet | 2 |
| 37 | cursor | `hvp_moves_like_cup` | 10x3 | `\e[2;4fX\e[fY` | screen `["Y","   X",""]`, cursor (0,1) | CH | 2 | V:HVP | 2 |
| 38 | cursor | `cup_zero_parameters_mean_one` | 10x3 | `abc\e[2;0HX\e[0;3HY` | screen `["abY","X",""]`, cursor (0,3) | CH | 2 | V:HVP | 2 |
| 39 | cursor | `decom_set_homes_to_the_top_margin` | 10x5 | `\e[2;4r\e[5;5H\e[?6hX` | screen `["","X","","",""]`, cursor (1,1) | D6 | 2 | U (DECOM), V:DECOM | 2 |
| 40 | cursor | `decstbm_rejects_top_not_above_bottom` | 5x3 | `\e[2;1HX\e[3;3r\nY` | screen `["","X"," Y"]`, cursor (2,2) | Cr | 2 | V:DECSTBM, x:cp CASE_DECSTBM | 2 |
| 41 | cursor | `decstbm_without_parameters_selects_the_whole_screen` | 5x3 | `\e[2;3r\e[3;1Hxy\e[ra\r\nb\r\nc\r\nd` | screen `["b","cy","d"]`, scrollback `["a"]`, cursor (2,1) | Cr | 2 | V:DECSTBM | 2 |
| 42 | cursor | `decstbm_homes_to_the_margin_in_origin_mode` | 10x5 | `\e[?6h\e[2;4rX` | screen `["","X","","",""]`, cursor (1,1) | Cr, D6 | 1 | x:cp CASE_DECSTBM (`CursorSet(screen, 0, 0, xw->flags)`) | 2 |
| 43 | cursor | `lf_below_the_region_stops_at_the_last_row` | 5x4 | `\e[1;2r\e[4;1Ha\nb` | screen `["","","","ab"]`, scrollback `[]`, cursor (3,2) | BR | 2 | x:cur xtermIndex | 2 |
| 44 | tabs | `ht_moves_to_the_next_stop` | 20x1 | `a\tb\tc` | screen `["a       b       c"]`, cursor (0,17) | HT, BT | 2 | U (HT), x:tabs TabReset | 5 |
| 45 | tabs | `ht_stops_at_the_last_column` | 10x1 | `a\t\t\tX` | screen `["a        X"]`, cursor (0,9), pending_wrap true | HT | 2 | U (HT), x:tabs TabToNextStop | 5 |
| 46 | tabs | `ht_with_pending_wrap_stays_at_the_margin` | 5x2 | `abcde\tX` | screen `["abcde","X"]`, cursor (1,1), wrapped `[0]` | HT, PW | 1 | x:tabs TabToNextStop, x:cp CASE_TAB | pre |
| 47 | tabs | `ht_does_not_erase` | 10x1 | `abcdefghij\r\tX` | screen `["abcdefghXj"]`, cursor (0,9) | HT | 2 | U (HT) | 5 |
| 48 | tabs | `cht_moves_forward_n_stops` | 30x1 | `\e[2IX` | screen `["16× X"]` (16 spaces then `X`), cursor (0,17) | CI | 2 | V:CHT | 5 |
| 49 | tabs | `cbt_moves_back_n_stops` | 30x1 | `\e[20G\e[2ZX` | screen `["8× X"]`, cursor (0,9) | CI | 2 | V:CBT | 5 |
| 50 | tabs | `cbt_stops_at_column_zero` | 30x1 | `abcd\e[3ZX` | screen `["Xbcd"]`, cursor (0,1) | CI | 2 | V:CBT | 5 |
| 51 | tabs | `tbc_clears_the_stop_at_the_cursor` | 30x1 | `\e[9G\e[g\r\tX` | screen `["16× X"]`, cursor (0,17) | Cg | 2 | V:TBC | 5 |
| 52 | tabs | `tbc3_clears_every_stop` | 30x1 | `\e[3g\tX` | screen `["29× X"]`, cursor (0,29), pending_wrap true | Cg, BT | 2 | V:TBC, x:tabs | 5 |
| 53 | tabs | `tab_stops_survive_a_resize` | 20x1 | `\e[17G\e[g`; resize [10,1]; resize [30,1]; `\r\t\tX` | screen `["24× X"]`, cursor (0,25) | BT | 1 | x:tabs (fixed `MAX_TABS` array; TabReset only at init and RIS) | 5 |
| 54 | tabs | `tbc3_then_grow_adds_no_stops` | 10x1 | `\e[3g`; resize [20,1]; `\tX` | screen `["19× X"]`, cursor (0,19), pending_wrap true | BT, Cg | 1 | x:tabs TabZonk | 5 |
| 55 | erase | `ed0_erases_from_the_cursor_down` | 5x3 | `aaaaa\r\nbbbbb\r\nccccc\e[2;3H\e[J` | screen `["aaaaa","bb",""]`, cursor (1,2) | J0 | 2 | V:ED | 9 |
| 56 | erase | `ed0_blanks_take_only_the_background` | 5x2 | `ab\e[1;4;41m\e[1;1H\e[J` | screen `["",""]`, cells (0,0) bg `1` attrs `[]`, (1,4) bg `1` attrs `[]` | J0, BB | 1 | x:ti `bce`, x:util ClearBelow | 9 |
| 57 | erase | `ed0_clears_pending_wrap` | 5x2 | `abcde\e[JX` | screen `["abcdX",""]`, cursor (0,4) | J0, PW | 1 | x:util ClearBelow, ClearRight | 9 |
| 58 | erase | `el0_erases_to_the_end_of_the_line` | 10x1 | `abcdefgh\e[4G\e[K` | screen `["abc"]`, cursor (0,3) | K0 | 2 | V:EL | 9 |
| 59 | erase | `el0_with_pending_wrap_erases_the_last_column` | 5x2 | `abcde\e[K` | screen `["abcd",""]`, cursor (0,4), pending_wrap false | K0, PW | 1 | x:util ClearRight | 9 |
| 60 | erase | `el1_erases_through_the_cursor` | 10x1 | `abcdefgh\e[4G\e[1K` | screen `["    efgh"]`, cursor (0,3) | K1 | 2 | V:EL | 9 |
| 61 | erase | `el2_erases_the_line` | 10x2 | `abc\r\ndef\e[1;2H\e[2K` | screen `["","def"]`, cursor (0,1) | K1 | 2 | V:EL | 9 |
| 62 | erase | `el0_repairs_a_split_wide_char` | 10x1 | `a中b\e[3G\e[K` | screen `["a"]`, cursor (0,2), cells (0,1) kind `narrow` | K0, OW | 1 | x:util ClearRight (`DamagedCurCells`) | 9 |
| 63 | erase | `ech_erases_without_moving` | 10x1 | `abcdefgh\e[3G\e[3X` | screen `["ab   fgh"]`, cursor (0,2) | CX | 2 | V:ECH | 9 |
| 64 | erase | `ech_repairs_a_wide_char_at_its_end` | 6x1 | `ab中cd\e[2G\e[2X` | screen `["a   cd"]`, cursor (0,1), cells (0,3) kind `narrow` | CX, OW | 1 | x:util ClearRight | 9 |
| 65 | erase | `ech_stops_at_the_end_of_the_line` | 5x2 | `abcde\r\nfg\e[1;3H\e[99X` | screen `["ab","fg"]`, cursor (0,2) | CX | 2 | V:ECH | 9 |
| 66 | erase | `lf_scroll_fills_with_the_background` | 5x2 | `a\e[44m\r\n\r\n` | screen `["",""]`, scrollback `["a"]`, cells (0,0) bg `default`, (1,0) bg `4` | BB | 1 | x:ti `bce`, x:util xtermScroll | 3 |
| 67 | edit | `ich_inserts_blanks_and_drops_off_the_edge` | 6x1 | `abcdef\e[3G\e[2@` | screen `["ab  cd"]`, cursor (0,2) | C@ | 2 | V:ICH | 10 |
| 68 | edit | `ich_blanks_take_only_the_background` | 6x1 | `abc\e[1;44m\e[1G\e[@` | screen `[" abc"]`, cursor (0,0), cells (0,0) bg `4` attrs `[]` | C@, BB | 1 | x:ti `bce`, x:util InsertChar | 10 |
| 69 | edit | `ich_repairs_a_wide_char_pushed_off_the_edge` | 5x1 | `abc中\e[1G\e[@` | screen `[" abc"]`, cursor (0,0), cells (0,4) kind `narrow` | C@, OW | 1 | x:util InsertChar | 10 |
| 70 | edit | `dch_fills_with_the_background` | 6x1 | `abcdef\e[44m\e[1G\e[2P` | screen `["cdef"]`, cursor (0,0), cells (0,4) bg `4`, (0,5) bg `4` | CP, BB | 1 | x:ti `bce`, x:util DeleteChar | 10 |
| 71 | edit | `dch_repairs_a_split_wide_char` | 6x1 | `a中bcd\e[3G\e[P` | screen `["a bcd"]`, cursor (0,2), cells (0,1) kind `narrow` | CP, OW | 1 | x:util DeleteChar | 10 |
| 72 | edit | `il_inserts_lines_at_column_zero` | 5x4 | `a\r\nb\r\nc\r\nd\e[2;3H\e[L` | screen `["a","","b","c"]`, cursor (1,0) | CL | 1 | V:IL, x:util InsertLine | 10 |
| 73 | edit | `il_in_a_region_drops_lines_at_the_bottom_margin` | 5x5 | `a\r\nb\r\nc\r\nd\r\ne\e[2;4r\e[2;1H\e[2L` | screen `["a","","","b","e"]`, cursor (1,0) | CL, BR | 2 | V:IL | 10 |
| 74 | edit | `il_outside_the_region_does_nothing` | 5x4 | `a\r\nb\r\nc\r\nd\e[1;2r\e[4;3H\e[L` | screen `["a","b","c","d"]`, cursor (3,2) | CL, BR | 2 | V:IL | 2 |
| 75 | edit | `il_blanks_take_only_the_background` | 5x2 | `ab\e[1;41m\e[L` | screen `["","ab"]`, cursor (0,0), cells (0,0) bg `1` attrs `[]` | CL, BB | 1 | x:ti `bce`, x:util InsertLine | 10 |
| 76 | edit | `dl_deletes_lines_at_column_zero` | 5x4 | `a\r\nb\r\nc\r\nd\e[2;3H\e[M` | screen `["a","c","d",""]`, cursor (1,0) | CM | 1 | V:DL, x:util DeleteLine | 10 |
| 77 | edit | `dl_in_a_region` | 5x5 | `a\r\nb\r\nc\r\nd\r\ne\e[2;4r\e[2;1H\e[2M` | screen `["a","d","","","e"]`, cursor (1,0) | CM, BR | 2 | V:DL | 10 |
| 78 | edit | `dl_outside_the_region_does_nothing` | 5x4 | `a\r\nb\r\nc\r\nd\e[1;2r\e[4;3H\e[M` | screen `["a","b","c","d"]`, cursor (3,2) | CM, BR | 2 | V:DL | 2 |
| 79 | edit | `rep_repeats_the_last_printed_char` | 10x1 | `a\e[3b` | screen `["aaaa"]`, cursor (0,4) | Cb | 1 | X (REP), E 8.3.103, x:cp CASE_REP | 10 |
| 80 | edit | `rep_after_a_control_does_nothing` | 10x1 | `a\e[2b\r\e[3bX` | screen `["Xaa"]`, cursor (0,1) | Cb | 1 | x:cp (doparse `lastchar` reset) | 10 |
| 81 | edit | `rep_after_a_sequence_does_nothing` | 10x1 | `ab\e[b\e[1m\e[3b` | screen `["abb"]`, cursor (0,3) | Cb | 1 | x:cp (doparse `lastchar` reset) | 10 |
| 82 | edit | `rep_twice_repeats_once` | 10x1 | `a\e[2b\e[2b` | screen `["aaa"]`, cursor (0,3) | Cb | 1 | x:cp (doparse `lastchar` reset) | 10 |
| 83 | edit | `rep_repeats_a_wide_char` | 10x1 | `中\e[2b` | screen `["中中中"]`, cursor (0,6) | Cb | 1 | x:cp CASE_REP (`CharWidth > 0`) | 10 |
| 84 | edit | `rep_wraps_like_printing` | 5x2 | `a\e[6b` | screen `["aaaaa","aa"]`, wrapped `[0]`, cursor (1,2) | Cb | 1 | x:cp CASE_REP (`dotext`) | 10 |
| 85 | edit | `irm_inserts_before_printing` | 6x1 | `abcd\e[1G\e[4hXY` | screen `["XYabcd"]`, cursor (0,2) | M4, BI | 2 | V:IRM | 10 |
| 86 | edit | `irm_drops_characters_past_the_edge` | 5x1 | `abcde\e[1G\e[4hX` | screen `["Xabcd"]`, cursor (0,1) | M4, BI | 2 | V:IRM | 10 |
| 87 | edit | `irm_repairs_a_wide_char_pushed_off` | 5x1 | `abc中\e[1G\e[4hX` | screen `["Xabc"]`, cursor (0,1), cells (0,4) kind `narrow` | BI, OW | 1 | x:util InsertChar (insert mode calls it) | 10 |
| 88 | edit | `irm_reset_replaces_again` | 5x1 | `abc\e[1G\e[4hX\e[4lY` | screen `["XYbc"]`, cursor (0,2) | M4 | 2 | V:IRM | 10 |
| 89 | edit | `irm_damages_only_the_written_row` (j) | 10x3 | `\e[4h`; take_damage; `\e[2;1Hx` | damage `{ rows = [1], full = false, cursor_or_modes = true }` | M4, DT | 4 | D | 2 |
| 90 | edit | `scosc_scorc_save_and_restore` | 10x3 | `\e[2;3H\e[1m\e[s\e[m\e[3;5HX\e[uY` | screen `["","  Y","    X"]`, cursor (1,3), cells (1,2) attrs `["bold"]`, (2,4) attrs `[]` | Cs, Cu | 2 | V:SCOSC, V:SCORC | 7 |
| 91 | edit | `csi_s_with_a_parameter_does_not_save` | 10x3 | `ab\e[2;3H\e[1s\e[3;5H\e[uX` | screen `["Xb","",""]`, cursor (0,1) | Cs | 1 | x:cp CASE_ANSI_SC (`only_default()`) | 7 |
| 92 | edit | `csi_u_restores_the_decsc_slot` | 10x3 | `\e[2;3H\e7\e[3;5H\e[uX` | screen `["","  X",""]`, cursor (1,3) | Cu, E7 | 1 | x:cp CASE_ANSI_RC (falls through to CASE_DECRC) | 7 |
| 93 | scroll | `xthimouse_form_is_consumed` | 5x3 | `a\r\nb\r\nc\e[1;2;3;4;5T` | screen `["a","b","c"]`, cursor (2,1) | CT | 3 | X (XTHIMOUSE), inventory tier won't | pre |
| 94 | scroll | `su_scrolls_into_scrollback` | 5x3 | `a\r\nb\r\nc\e[2S` | screen `["c","",""]`, scrollback `["a","b"]`, cursor (2,1) | CS | 2 | X (SU), inventory decision 9 | 8 |
| 95 | scroll | `su_in_a_region_keeps_scrollback_empty` | 5x4 | `a\r\nb\r\nc\r\nd\e[2;3r\e[S` | screen `["a","c","","d"]`, scrollback `[]`, cursor (0,0) | CS, BR | 2 | X, inventory decision 9 | 8 |
| 96 | scroll | `su_clamps_its_count_to_the_region` | 5x3 | `a\r\nb\r\nc\e[9S` | screen `["","",""]`, scrollback `["a","b","c"]`, cursor (2,1) | CS | 1 | x:util xtermScroll | 8 |
| 97 | scroll | `sd_scrolls_down` | 5x3 | `a\r\nb\r\nc\e[T` | screen `["","a","b"]`, scrollback `[]`, cursor (2,1) | CT | 2 | X (SD) | 8 |
| 98 | scroll | `sd_in_a_region` | 5x4 | `a\r\nb\r\nc\r\nd\e[2;3r\e[T` | screen `["a","","b","d"]`, cursor (0,0) | CT, BR | 2 | X (SD), x:util RevScroll | 8 |
| 99 | scroll | `sd_blanks_take_the_background` | 5x2 | `a\e[41m\e[T` | screen `["","a"]`, cursor (0,1), cells (0,0) bg `1` | CT, BB | 1 | x:ti `bce`, x:util RevScroll | 8 |
| 100 | sgr | `sgr0_resets_everything` | 10x1 | `\e[1;3;4;7;31;42mA\e[0mB\e[1mC\e[mD` | cells (0,0) attrs `["bold","italic","underline","inverse"]` fg `1` bg `2`; (0,1) attrs `[]` fg `default` bg `default`; (0,2) attrs `["bold"]`; (0,3) attrs `[]` fg `default` bg `default` | S0 | 2 | V:SGR, E 8.3.117 | 3 |
| 101 | sgr | `sgr_empty_parameter_is_zero` | 10x1 | `\e[1m\e[;3mA` | cells (0,0) attrs `["italic"]` | S0 | 1 | X (SGR Ps = 0 default) | 3 |
| 102 | sgr | `sgr_bold_faint_italic` | 10x1 | `\e[1mA\e[2mB\e[22;3mC` | (0,0) `["bold"]`; (0,1) `["bold","dim"]`; (0,2) `["italic"]` | S1, S22 | 1 | X, x:cp CASE_SGR | 3 |
| 103 | sgr | `sgr_underline_on_off_single` | 10x1 | `\e[4mA\e[4:0mB\e[4:1mC\e[24mD` | (0,0) `["underline"]`; (0,1) `[]`; (0,2) `["underline"]`; (0,3) `[]` | S4 | 4 | K | 3 |
| 104 | sgr | `sgr_styled_underlines` | 10x1 | `\e[4:2mA\e[4:3mB\e[4:4mC\e[4:5mD` | (0,0) `["double-underline"]`; (0,1) `["undercurl"]`; (0,2) `["dotted-underline"]`; (0,3) `["dashed-underline"]` | S42 | 4 | K | 3 |
| 105 | sgr | `sgr_blink` | 10x1 | `\e[5mA\e[6mB\e[25mC` | (0,0) `["blink"]`; (0,1) `["rapid-blink"]`; (0,2) `[]` | S5, S22 | 3 | E 8.3.117 (5, 6), X | 3 |
| 106 | sgr | `sgr_inverse_hidden_strike` | 10x1 | `\e[7mA\e[8mB\e[9mC\e[27;28;29mD` | (0,0) `["inverse"]`; (0,1) `["inverse","hidden"]`; (0,2) `["inverse","hidden","strike"]`; (0,3) `[]` | S7, S22 | 1 | X | 3 |
| 107 | sgr | `sgr_attribute_off_codes` | 10x1 | `\e[1;2;3;4;5;7;8;9m\e[22mA\e[23mB\e[24mC\e[25mD\e[27mE\e[28mF\e[29mG` | A `["italic","underline","blink","inverse","hidden","strike"]`; B `["underline","blink","inverse","hidden","strike"]`; C `["blink","inverse","hidden","strike"]`; D `["inverse","hidden","strike"]`; E `["hidden","strike"]`; F `["strike"]`; G `[]` (cols 0-6) | S22 | 1 | X, x:cp CASE_SGR | 3 |
| 108 | sgr | `sgr24_ends_every_underline_kind` | 10x1 | `\e[21mA\e[24mB\e[4:3mC\e[24mD` | (0,0) `["double-underline"]`; (0,1) `[]`; (0,2) `["undercurl"]`; (0,3) `[]` | S22 | 1 | x:cp CASE_SGR case 24 | 3 |
| 109 | sgr | `sgr_palette_foreground` | 10x1 | `\e[30mA\e[37mB\e[90mC\e[97mD\e[39mE` | fg (0,0) `0`, (0,1) `7`, (0,2) `8`, (0,3) `15`, (0,4) `default` | S30 | 1 | X | 3 |
| 110 | sgr | `sgr_palette_background` | 10x1 | `\e[40mA\e[47mB\e[100mC\e[107mD\e[49mE` | bg `0`, `7`, `8`, `15`, `default` (cols 0-4) | S40 | 1 | X | 3 |
| 111 | sgr | `sgr_256_colors_both_forms` | 10x1 | `\e[38;5;196mA\e[38:5:21mB\e[48;5;46mC\e[48:5:226mD` | (0,0) fg `196`; (0,1) fg `21`; (0,2) fg `21` bg `46`; (0,3) fg `21` bg `226` | S38 | 1 | X, x:cp parse_extended_colors | 3 |
| 112 | sgr | `sgr_256_color_out_of_range_is_ignored` | 10x1 | `\e[31m\e[38;5;300mA` | (0,0) fg `1` | S38 | 1 | x:cp parse_extended_colors (`okIndexedColor`) | 3 |
| 113 | sgr | `sgr_truecolor_all_forms` | 10x1 | `\e[38;2;1;2;3mA\e[38:2::4:5:6mB\e[38:2:0:7:8:9mC\e[38:2:10:11:12mD\e[48;2;13;14;15mE` | fg (0,0) `#010203`, (0,1) `#040506`, (0,2) `#070809`, (0,3) `#0a0b0c`; (0,4) bg `#0d0e0f` | S382 | 1 | X, x:cp parse_extended_colors | 3 |
| 114 | sgr | `sgr_mixed_separator_forms` | 10x1 | `\e[38;5:9mA\e[38;2:1:2:3mB` | (0,0) fg `9`; (0,1) fg `#010203` | S38, S382 | 1 | x:cp parse_extended_colors ("accept CSI 38 ; 5 : 1 m") | 3 |
| 115 | sgr | `sgr_parameters_after_a_color_apply` | 10x1 | `\e[38;2;1;2;3;1mA` | (0,0) fg `#010203` attrs `["bold"]` | S382 | 1 | x:cp parse_extended_colors | 3 |
| 116 | sgr | `sgr_unsupported_color_spaces_are_consumed` | 10x1 | `\e[31;42m\e[38:1mA\e[38:3:0:1:2:3mB\e[48:4:0:1:2:3:4mC\e[38:0mD` | (0,0)-(0,3) fg `1` bg `2` attrs `[]` | S380 | 1 | x:cp CASE_SGR (sub-parameters belong to the item), parse_extended_colors (default) | 3 |
| 117 | sgr | `sgr_underline_color` (j) | 10x1 | `\e[58;5;196mA\e[58:2::1:2:3mB\e[58:5:21mC\e[58;2;4;5;6mD\e[59mE` | underline_color (0,0) `196`, (0,1) `#010203`, (0,2) `21`, (0,3) `#040506`, (0,4) `default` | S58 | 4 | K | 3 |
| 118 | sgr | `sgr_subparameters_on_other_codes_are_ignored` | 10x1 | `\e[1:2;3mA\e[3:1;4mB` | (0,0) `["italic"]`; (0,1) `["italic","underline"]` | SSP | 1 | x:cp CASE_SGR ("unexpected subparameter") | 3 |
| 119 | sgr | `sgr_unknown_codes_are_ignored` | 10x1 | `\e[1;10;26;50;53;73;221;4mA` | (0,0) `["bold","underline"]` | Cm | 1 | x:cp CASE_SGR (default) | 3 |
| 120 | sgr | `sgr_many_parameters_in_one_sequence` | 10x1 | `\e[1;2;3;4;7;8;9;31;42mA` | (0,0) attrs `["bold","dim","italic","underline","inverse","hidden","strike"]` fg `1` bg `2` | Cm | 2 | E 8.3.117, X | 3 |
| 121 | modes | `lnm_applies_to_vt_and_ff` | 10x3 | `\e[20hab\x0bcd\x0cef` | screen `["ab","cd","ef"]`, cursor (2,2) | M20, LF | 2 | V:LNM | pre |
| 122 | modes | `lnm_reset_restores_plain_linefeed` | 10x3 | `\e[20h\e[20lab\ncd` | screen `["ab","  cd",""]`, cursor (1,4) | M20 | 2 | V:LNM | pre |
| 123 | modes | `sm_rm_set_and_reset_several_modes` (j) | 10x1 | `\e[4;20h\e[4l` | modes set `["20"]`, reset `["4"]` | Ch | 2 | E 8.3.125, E 8.3.106 | pre |
| 124 | modes | `decset_decrst_several_modes` (j) | 10x1 | `\e[?6;2004h\e[?6l` | modes set `["?2004"]`, reset `["?6"]` | Cq | 2 | X (DECSET, DECRST) | pre |

Rows of row 02 already covered by an existing case: `CSI Ps A`, `CSI Ps ; Ps H` · `f`, `CSI 1 J`, `CSI Ps P`,
`CSI Pt ; Pb r`, `SM 20`, `DECSET 6`, `SGR 21` (`corpus/csi.toml`, `modes.toml`, `sgr.toml`). The 60 other row-02 keys
of `uncovered.txt` are each named above.

- [ ] **Step 1: Check every ruling against its sources.** Fetch each source of the row (curl or a browser fetch; the
  xterm files from `https://raw.githubusercontent.com/ThomasDickey/xterm-snapshots/fe8ad11/<file>`) and copy the
  deciding sentence into `sources` as `"<source, URL or file and function (line)>: \"<quote>\""`, one source per
  entry. The rulings of § Rules this plan implements are the claims to check. If a source contradicts a proposed
  value, follow the source, note it for "Deviations from this plan", and change the matching unit test of the owning
  task before that task runs. Sources that contradict each other: stop and report.
- [ ] **Step 2: Write the eight corpus files** (header comment as in `corpus/c0.toml`, naming the xterm snapshot);
  cases in table order. Check: `cargo test -p vt-diff --test conformance -- corpus_loads covers_name_inventory_keys` →
  both pass.
- [ ] **Step 3: Run and read the failures.** `cargo test -p vt-diff --test conformance failures_match_known_failures`
  → FAIL. On `jetty-vt` exactly the cases whose After column is a task number fail (114 cases). On rio and alacritty,
  predicted from the inventory (record what actually fails, after checking each failure against the sources, never
  against the engine): both fail 2, 5, 7, 22, 46, 59, 72, 76, 80, 81, 82, 87; rio fails 56, 75; alacritty fails 62,
  64, 69, 71, 116. Cases 13, 14, 89, 117, 123, 124 and every case naming `blink`, `rapid-blink`, `dotted-underline`,
  `dashed-underline` or `underline_color` are not supported on rio and alacritty. A difference from these predictions
  is not an error by itself; a `jetty-vt` failure of a "pre" case is a 01 bug: stop and report.
- [ ] **Step 4: Show every "pre" case failing once.** For each of 13, 14, 15, 19, 46, 93, 121-124: change one expected
  value (cursor column + 1, or the mode list swapped), run `cargo run -p vt-diff -- conformance | grep <name>` → the
  case fails on `jetty-vt` with a message naming the field; restore the value.
- [ ] **Step 5: Record the known failures.** One `[[failure]]` per (engine, case): rio and alacritty reasons say what
  the engine does instead (from the mismatch message); `jetty-vt` reasons read
  `"<what it does>; body: plan 02 (<ops function>)"`.
- [ ] **Step 6: Regenerate the coverage ratchet.**
  `cargo run -p vt-diff -- uncovered > tools/vt-diff/corpus/uncovered.txt && wc -l < tools/vt-diff/corpus/uncovered.txt`
  → U − 60. `git diff --stat tools/vt-diff/corpus/uncovered.txt` → 60 deletions, 0 insertions; the deleted lines are
  the 60 keys of the legend not listed as already covered.
- [ ] **Step 7: Run the suite.** `cargo test -p vt-diff` → every test passes (name the count);
  `cargo run -p vt-diff -- conformance | tail -1` → `cases:` the Task 0 count + 124.
- [ ] **Step 8: Gate and commit:** `test(vt-diff): cases for grid operations, SGR, tabs and charsets` (stage
  `tools/vt-diff/corpus`).

**Every later task ends the same way** (call it "clear the hand-offs"): run
`cargo test -p vt-diff --test conformance failures_match_known_failures` → FAIL listing stale entries; delete exactly
those entries; every case whose After column is this task must be among them (one that still fails is this task's
bug: fix it); rerun → PASS. A case reported as an unexpected `jetty-vt` failure that has no entry (it passed by accident while
stubs were empty) gets its entry back with the reason naming the task whose After column it has. Task 2 also deletes
01's hand-offs `cup_overwrite` and `cuu_stops_at_top_margin`, Task 3 `sgr21_double_underline`, Task 9
`ed1_cursor_row1_clears_row0`, Task 10 `dch_past_right_edge` (when stale). Every task 2-10 therefore also modifies
`tools/vt-diff/corpus/known-failures.toml`, and its commit stages the task's files by path plus that file.

### Task 2: Cursor motion, margins and origin mode

**Files:** create `crates/jetty-vt/tests/ops/main.rs` (`mod common; mod cursor;` and later tasks' modules),
`tests/ops/common.rs`, `tests/ops/cursor.rs`; modify `src/ops/cursor.rs`, `src/ops/scroll.rs` (`set_margins` only),
`tools/vt-diff/corpus/known-failures.toml`.

**Interfaces:**
- Consumes: `Ctx { state, .. }`, `Ctx::screen`, `Sequence`, `Params::{value, value_or, len}`, `Screen { cursor,
  margins, grid }`, `Margins::region`, `Modes::dec(DecMode::Origin)`, `Grid::size`.
- Produces (`ops::cursor`, routed shapes of plan 01): `up`, `down` (CUD), `row_relative` (VPR, D1),
  `forward` (CUF, HPR), `backward`, `next_line`, `previous_line`, `column` (CHA, HPA), `row` (VPA), `position` (CUP,
  HVP), each `pub(crate) fn name(ctx: &mut Ctx<'_>, seq: &Sequence<'_>)`; `pub(crate) fn origin_mode_changed(ctx: &mut
  Ctx<'_>, on: bool, was: bool)`; and for Tasks 7 and 10
  `pub(crate) fn go_to(screen: &mut Screen, origin: bool, row: u16, col: u16)`: 0-based; with `origin` the row is
  relative to `margins.top` and clamps to `[top, bottom]`, else to `[0, rows-1]`; the column clamps to `[0, cols-1]`;
  clears the pending wrap. `ops::scroll::set_margins(ctx, seq)` (DECSTBM).
- `tests/ops/common.rs` (every later task uses these): `pub fn run(cols: u16, rows: u16, bytes: &[u8]) -> Terminal`
  (`Config::new(Size::new(cols, rows))`, fed through a `Discard` sink with one `Instant`), `pub fn feed(t: &mut
  Terminal, bytes: &[u8])`, `pub fn text(t: &Terminal, row: usize) -> String` (chars, spacers skipped, zero-width marks
  appended, trailing spaces trimmed), `pub fn history_text(t: &Terminal) -> Vec<String>`, `pub fn cell(t: &Terminal,
  row: usize, col: usize) -> Cell`, `pub fn style(t: &Terminal, row: usize, col: usize) -> Style`, `pub fn at(t:
  &Terminal) -> (u16, u16, bool)` (row, col, pending wrap). Each helper is added by the first task whose tests use it,
  so none is dead code under `-D warnings`.

Motion rules: counts are `value_or(i, 1)`. CUU stops at `margins.top` if the cursor is at or below it, else at row 0;
CUD stops at `margins.bottom` if the cursor is at or above it, else at the last row; VPR is `go_to(origin, rel_row +
n, col)` with `rel_row` the row relative to the top margin in origin mode; CUF and HPR stop at the last column; CUB
stops at column 0 (no reverse wrap); CNL/CPL are CUD/CUU then column 0; CHA/HPA set the column (clamped); VPA is
`go_to(origin, n-1, col)`; CUP/HVP are `go_to(origin, row-1, col-1)`. All clear the pending wrap. DECSTBM: top =
`value_or(0, 1)`, bottom = `value(1)` if `len() >= 2` and `1..=rows` else rows; accepted only if bottom > top, then
`margins = (top-1, bottom-1)` and `go_to(origin, 0, 0)`; otherwise nothing changes. `origin_mode_changed`:
`go_to(on, 0, 0)` on every set and reset.

- [ ] **Step 1: Write the failing tests** (`tests/ops/cursor.rs`)

```rust
#[test] fn cuu_cud_stop_at_the_margins() {
    // 10x6 "\e[2;4r": "\e[3;1H\e[9A" -> row 1; "\e[3;1H\e[9B" -> row 3; "\e[6;1H\e[9A" -> row 1 (from below the region
    // the top margin still stops it: cursor at row 5 >= top); "\e[1;1H\e[9A" -> row 0; "\e[6;1H\e[9B" -> row 5
}
#[test] fn motion_outside_the_region() {
    // 10x6 "\e[3;4r": from row 0, "\e[9A" -> 0 and "\e[1B" -> 1; from row 5, "\e[9B" -> 5 and "\e[9A" -> 2
}
#[test] fn vpr_ignores_the_bottom_margin() { /* 10x6 "\e[2;3r\e[2;1H\e[9e" -> (5,0); with "\e[?6h" first: (2,0) */ }
#[test] fn horizontal_motion_clamps() {
    // 5x1: "\e[9C" -> col 4; "\e[9D" -> 0; "\e[3a" -> 3; "\e[99G" -> 4; "\e[2`" -> 1; "\e[0C" moves 1 ("\e[2G\e[0C" -> 2)
}
#[test] fn cnl_and_cpl_return_to_column_zero() { /* 10x4 "ab\e[2E" -> (2,0); "\e[F" -> (1,0); "\e[9F" -> (0,0) */ }
#[test] fn vpa_and_cup_with_and_without_origin() {
    // 10x5 "\e[2;4r": "\e[9;9H" -> (4,8); "\e[2d" -> (1,8); "\e[?6h" -> (1,0); "\e[9;9H" -> (3,8); "\e[2d" -> (2,8);
    // "\e[H" -> (1,0); "\e[?6l" -> (0,0); "\e[;5H" -> (0,4); "\e[0;0H" -> (0,0)
}
#[test] fn decstbm_sets_validates_and_homes() {
    // 10x5 rows "a".."e" (fed "a\r\nb\r\nc\r\nd\r\ne"), then "\e[3;3H\e[2;4r" -> (0,0); "\e[4;1H\n" scrolls rows
    // 1..=3 only: rows "a","c","d","","e", cursor (3,0); on fresh terminals: "\e[3;3H\e[4;2r" -> cursor stays (2,2) and
    // the region stays whole; "\e[3;3H\e[r" -> (0,0); "\e[2;99r" -> region rows 1..=4; "\e[6;9r" -> rejected
}
#[test] fn origin_mode_homes_on_set_and_reset() { /* 10x5 "\e[2;4r\e[5;5H\e[?6h" -> (1,0); "\e[5;5H\e[?6l" -> (0,0) */ }
#[test] fn cursor_motion_clears_pending_wrap() {
    // 5x3, each of "\e[A","\e[B","\e[e","\e[C","\e[a","\e[D","\e[E","\e[F","\e[G","\e[`","\e[d","\e[H","\e[f","\e[r",
    // "\e[?6h": after "\e[2;1Habcde" (pending at (1,4)) the operation leaves pending false
}
#[test] fn huge_counts_clamp() {
    // 80x24 from (0,0): "\e[65535B" -> row 23; "\e[65535C" -> col 79; "\e[65535A" -> row 0; "\e[65535D" -> col 0;
    // "\e[65535e" -> row 23; "\e[65535;65535H" -> (23,79); "\e[65535G" -> col 79; "\e[65535d" -> row 23;
    // 1x1: each of those plus "\e[65535a","\e[65535E","\e[65535F","\e[65535;65535r" -> no panic, cursor (0,0)
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --test ops cursor` → 9 tests, all FAIL (stubs).
- [ ] **Step 3: Implement** `go_to`, the motion functions, `origin_mode_changed` and `set_margins` per the rules
  above; delete their stub `#[expect]`s. The origin flag is read from `ctx.state.modes`.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt --test ops cursor` → 9 passed, 0 failed.
- [ ] **Step 5: Clear the hand-offs** (cases 22-43, 74, 78, 89, and `cup_overwrite`, `cuu_stops_at_top_margin`).
- [ ] **Step 6: Gate and commit:** `feat(jetty-vt): cursor motion, margins and origin mode` (stage
  `crates/jetty-vt/src/ops/cursor.rs crates/jetty-vt/src/ops/scroll.rs crates/jetty-vt/tests/ops
  tools/vt-diff/corpus/known-failures.toml`).

### Task 3: SGR, the pen and the erase style

**Files:** modify `src/ops/sgr.rs`, `tests/ops/main.rs`; create `tests/ops/sgr.rs`; modify `known-failures.toml`.

**Interfaces:**
- Consumes: `Style`, `Color`, `Attrs`, `Underline`, `Blink`, `StyleId`, `Styles::{get, intern}`, `Cursor { pen,
  erase }`, `Params::iter`.
- Produces: `pub(crate) fn sgr(ctx: &mut Ctx<'_>, seq: &Sequence<'_>)` (routed);
  `pub(crate) fn apply<'p>(style: &mut Style, params: impl IntoIterator<Item = &'p [u16]>)` (pure; an empty iterator
  resets); private `fn extended_color<'p>(group: &[u16], rest: &mut impl Iterator<Item = &'p [u16]>) -> Option<Color>`
  (`None`: ignored, its parameters consumed); attribute bits are cleared with `Attrs::difference` (D5);
  private `fn set_pen(state: &mut State, style: Style)`: `cursor.pen = intern(style)`, `cursor.erase =
  intern(Style { bg: style.bg, ..Style::default() })` on the active screen.

`apply` table (one parameter group at a time; an empty group is 0; a group with sub-parameters whose code is not 4,
38, 48 or 58 is skipped): 0 → `Style::default()`; 1 BOLD, 2 FAINT, 3 ITALIC, 7 INVERSE, 8 HIDDEN, 9 STRIKE; 22 clears
BOLD and FAINT, 23 ITALIC, 27 INVERSE, 28 HIDDEN, 29 STRIKE; 4 → Single, `4:0` None, `4:1` Single, `4:2` Double, `4:3`
Curly, `4:4` Dotted, `4:5` Dashed, `4:n≥6` unchanged; 21 Double; 24 None; 5 Slow, 6 Rapid, 25 None; 30-37 fg
`Indexed(0..=7)`, 90-97 `Indexed(8..=15)`, 39 `Default`; 40-47, 100-107, 49 likewise for bg; 38, 48, 58 →
`extended_color` into fg, bg, underline_color; 59 underline_color `Default`; anything else ignored. `extended_color`:
with sub-parameters (`[38, 5, n]`, `[38, 2, r, g, b]`, `[38, 2, cs, r, g, b]`) everything is in the group; else the
next group decides: if it has sub-parameters (`[5, n]`, `[2, r, g, b]`) they hold the values, else the code is that
group's value and 5 takes one more group, 2 takes three, any other code none. Index > 255 or component > 255, or a
missing value: `None`.

- [ ] **Step 1: Write the failing tests**

```rust
// ops/sgr.rs, in-module; helper applied(start: Style, groups: &[&[u16]]) -> Style
#[test] fn empty_and_zero_reset() { /* from bold red: [] -> default; [[0]] -> default; [[1],[0],[3]] -> ITALIC only */ }
#[test] fn attributes_on_and_off() { /* [1],[2] -> BOLD|FAINT; +[22] -> empty; 3/23, 7/27, 8/28, 9/29 pairs */ }
#[test] fn underline_kinds() { /* [4] Single; [4,0] None; [4,1] Single; [4,2] Double; [4,3] Curly; [4,4] Dotted;
                                 [4,5] Dashed; [21] Double; [24] None; from Curly, [4,6] -> Curly */ }
#[test] fn blink_kinds() { /* [5] Slow; [6] Rapid; [25] None */ }
#[test] fn palette_colors() { /* [31] fg Indexed(1); [97] Indexed(15); [39] Default; [42] bg Indexed(2);
                                 [107] Indexed(15); [49] Default */ }
#[test] fn indexed_colors_both_forms() { /* [38],[5],[196] and [38,5,196] -> fg Indexed(196); [48,5,21] bg;
                                            from fg Indexed(1), [38],[5],[300] -> Indexed(1) */ }
#[test] fn truecolor_forms() { /* [38],[2],[1],[2],[3]; [38,2,0,1,2,3]; [38,2,9,1,2,3]; [38,2,1,2,3]; [38],[2,1,2,3]
                                 -> each Rgb(1,2,3); [38],[5,9] -> Indexed(9); [38],[2],[1],[2],[256] -> unchanged */ }
#[test] fn parameters_after_a_color_apply() { /* [38],[2],[1],[2],[3],[1] -> Rgb(1,2,3) and BOLD */ }
#[test] fn unsupported_color_spaces() { /* from fg Indexed(1): [38,1]; [38,3,0,1,2,3]; [48,4,0,1,2,3,4]; [38,0] -> fg and
                                          bg unchanged; [38],[1],[4] -> fg unchanged, underline Single */ }
#[test] fn underline_color() { /* [58],[5],[196] Indexed(196); [58,2,0,1,2,3] Rgb(1,2,3); [58,5,21]; [58],[2],[4],[5],[6]
                                  Rgb(4,5,6); [59] Default */ }
#[test] fn subparameters_on_other_codes_ignore_that_parameter() { /* [1,2],[3] -> ITALIC; [3,1],[4] -> Single only */ }
#[test] fn unknown_codes_are_ignored() { /* [1],[10],[26],[50],[53],[73],[221],[4] -> BOLD and Single */ }
#[test] fn truncated_colors_are_ignored() { /* from fg Indexed(1): [38]; [38],[5]; [38,2,1,2] -> fg Indexed(1) */ }
// tests/ops/sgr.rs
#[test] fn printed_cells_take_the_pen() { /* "\e[1;31mA\e[mB": A bold fg Indexed(1); B's style id == StyleId::DEFAULT */ }
#[test] fn equal_styles_share_an_id() { /* "\e[1mA\e[mx\e[1mB": cell(0,0).style() == cell(0,3).style() */ }
#[test] fn blanks_take_only_the_background() { /* 5x2 "a\e[1;4;41m\r\n\r\n": style(1,0) == Style { bg: Indexed(1), ..default } */ }
#[test] fn sgr_keeps_pending_wrap() { /* 5x2 "abcde\e[1mX": text(1) == "X" */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt sgr` → compile errors (`apply` is not defined).
- [ ] **Step 3: Implement** `apply`, `extended_color`, `without`, `set_pen`, `sgr`.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt sgr` → the 17 new tests (13 in-module, 4 in `ops`)
  pass; name the matched total.
- [ ] **Step 5: Clear the hand-offs** (cases 20, 21, 66, 100-120, and `sgr21_double_underline`).
- [ ] **Step 6: Gate and commit:** `feat(jetty-vt): SGR with styled underlines, extended colors and the erase style`.

### Task 4: Style storage without a cap, reclaimed by collection

**Files:** modify `src/grid/style.rs` (the `Styles` struct, its `impl` and rustdoc on `StyleId`/`Styles`; the value
types stay as 01 wrote them), `src/ops/sgr.rs`, `tests/ops/main.rs`; create `tests/ops/styles.rs`.

**Interfaces:**
- Consumes: `Screens::get(ScreenKind)`, `Screen { grid, cursor, saved }`, `Grid::{rows, history}`,
  `History::iter`, `Row::cells`, `Cell::style`.
- Produces (unchanged public API: `get`, `len`, `is_empty`; unchanged `pub(crate)`: `new`, `intern`):

```rust
// grid/style.rs
pub(crate) const COLLECT_FLOOR: usize = 1 << 16;
pub struct Styles { /* slots: Vec<Style>, index: BTreeMap<Style, StyleId>, free: Vec<u32> (descending, so pop() is
                       the lowest id), collect_at: usize, marks: Vec<u64> (reused) */ }
impl Styles {
    pub(crate) fn intern(&mut self, style: &Style) -> StyleId;  // existing id, else the lowest free id, else a new one
    #[must_use] pub(crate) fn wants_collect(&self) -> bool;      // len() > collect_at
    pub(crate) fn collect(&mut self, live: impl IntoIterator<Item = StyleId>);
}
// ops/sgr.rs
pub(crate) fn collect_styles(state: &mut State);   // roots: both screens' grid rows and history, cursor pen and
                                                   // erase, saved cursor pen and erase; run by sgr() when wants_collect
```

`collect`: mark `StyleId::DEFAULT` and every id `live` yields (ids past the table are ignored); every unmarked slot
leaves the index and reads as `Style::default()`; truncate the slots after the highest marked id; rebuild `free` from
the unmarked ids below it, descending; shrink `slots` when its capacity exceeds four times its length; set
`collect_at = max(COLLECT_FLOOR, 2 * len())`. Memory stays within about three times the live styles plus the floor
(about 48 bytes per style in `slots` and `index`); plan 07 measures it.

- [ ] **Step 1: Write the failing tests**

```rust
// grid/style.rs, in-module (01's four tests stay)
#[test] fn collect_frees_styles_no_cell_uses() { /* intern A, B, C; collect([a]) -> len 2; get(b) == default; get(a) == A */ }
#[test] fn collect_keeps_the_default() { /* collect([]) -> len 1, get(DEFAULT) == default */ }
#[test] fn freed_ids_are_reused_lowest_first() { /* ids 1, 2, 3; collect([3]); intern D -> 1, E -> 2, F -> 4 */ }
#[test] fn a_freed_style_interns_again() { /* intern B (2); collect([]); intern B -> get(id) == B, len 2 */ }
#[test] fn wants_collect_past_the_floor() { /* COLLECT_FLOOR - 1 distinct styles (len == COLLECT_FLOOR): false; one
                                              more: true; collect(every id) -> false */ }
#[test] fn collect_truncates_trailing_free_slots() { /* intern 100; collect([]); intern X -> StyleId 1 */ }
// tests/ops/styles.rs
#[test] fn gradient_keeps_every_visible_color() {
    // 100x1: 200_000 iterations i of "\e[38;2;{r};{g};{b}mX" with (r,g,b) = the bytes of i, "\r" every 100;
    // every cell (0,c) has fg Rgb of the last style printed at c; t.styles().len() <= 2 * 65_536 + 2
}
#[test] fn scrollback_styles_survive_a_collection() {
    // 10x3: "\e[38;2;1;2;3mA\e[m\r\n\r\n\r\n" (A into history), then 70_000 distinct truecolor styles printed on
    // cell (0,0) with "\r" between; history row 0 cell 0 style fg == Rgb(1,2,3)
}
#[test] fn a_saved_pen_survives_a_collection() { /* "\e[38;2;1;2;3m\e7\e[m", 70_000 distinct styles on one cell, "\e8X":
                                                   X fg Rgb(1,2,3) */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt style` → compile errors (`wants_collect`, `collect`
  are not defined). Comment out the six in-module tests once to see the three `ops` tests run and fail
  (`gradient_keeps_every_visible_color` on its bound), then restore them.
- [ ] **Step 3: Implement** the storage and `collect_styles`; `sgr` calls `collect_styles` after `set_pen` when
  `wants_collect()`. Rustdoc on `StyleId` and `Styles`: ids of styles no cell uses are reused after a collection, so an
  embedder reads a cell's style while it holds the terminal and never keeps an id across feeds.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt style` → the 9 new tests and 01's four `grid::style`
  tests pass; name the matched total.
- [ ] **Step 5: Clear the hand-offs** (none expected stale; the test passes unchanged).
- [ ] **Step 6: Gate and commit:** `feat(jetty-vt): style storage without a cap, reclaimed by collection` (the body
  names the design: interned `u32` ids, mark-and-sweep at twice the live size with a 65,536 floor, roots).

### Task 5: Tab stops

**Files:** modify `src/state/tabs.rs`, `src/ops/tabs.rs`, `tests/ops/main.rs`; create `tests/ops/tabs.rs`.

**Interfaces:**
- Consumes: `Screen { tabs, cursor }`, `Grid::size`.
- Produces:

```rust
// state/tabs.rs
pub(crate) struct TabStops { /* stops: Vec<u64>, tracked: u16 (columns whose state is known),
                                defaults_beyond: bool (false after clear_all) */ }
impl TabStops {
    pub(crate) fn new(cols: u16) -> Self;          // stops at 8, 16, ...; column 0 never holds a stop
    pub(crate) fn resize(&mut self, cols: u16);    // grow: columns past `tracked` get every-8 stops if defaults_beyond;
                                                   // shrink: nothing is dropped (D3)
    pub(crate) fn is_stop(&self, col: u16) -> bool;
    pub(crate) fn set(&mut self, col: u16);        // ignored for column 0
    pub(crate) fn clear(&mut self, col: u16);
    pub(crate) fn clear_all(&mut self);
    #[must_use] pub(crate) fn next(&self, col: u16, last: u16) -> u16;    // first stop after col, else last
    #[must_use] pub(crate) fn previous(&self, col: u16) -> u16;           // last stop before col, else 0
}
// ops/tabs.rs (routed): horizontal_tab(ctx), forward_tab(ctx, seq), backward_tab(ctx, seq), set_tab_stop(ctx),
// clear_tab_stops(ctx, seq)
```

HT and CHT move to `next` and keep the pending wrap; HT also marks the cell it leaves with `Cell::with_tab_start(true)`
when that cell is blank (`' '`, no zero-width marks) and the cursor moves (D6; 06's text extraction restores the tab); CBT moves to `previous` and clears it; CHT/CBT repeat
`value_or(0, 1)` times, stopping early once the cursor no longer moves; TBC 0 or none clears the stop at the cursor, 3
clears all, any other value does nothing.

- [ ] **Step 1: Write the failing tests**

```rust
// state/tabs.rs, in-module
#[test] fn default_stops_every_eight() { /* new(30): 8, 16, 24 stops; 0, 1, 7, 9 not */ }
#[test] fn next_and_previous() { /* new(30): next(0,29) 8; next(8,29) 16; next(24,29) 29; next(29,29) 29;
                                    previous(9) 8; previous(8) 0; previous(3) 0 */ }
#[test] fn set_and_clear() { /* set(3): next(0,29) 3; clear(8): next(3,29) 16; set(0): !is_stop(0) */ }
#[test] fn clear_all_leaves_no_stops() { /* next(0,29) 29 */ }
#[test] fn grow_gives_new_columns_default_stops() { /* new(10).resize(30): is_stop(16), is_stop(24) */ }
#[test] fn shrink_then_grow_keeps_stops() { /* new(30), set(13), clear(16), resize(10), resize(30): 13 yes, 16 no, 24 yes */ }
#[test] fn grow_after_clear_all_adds_no_stops() { /* new(10), clear_all, resize(30): next(0,29) 29 */ }
// tests/ops/tabs.rs
#[test] fn ht_moves_to_the_next_stop() { /* 20x1 "a\tb\tc": text "a       b       c", at (0,17,false) */ }
#[test] fn ht_at_the_last_column_keeps_pending_wrap() { /* 5x2 "abcde\tX": text(1) "X"; 10x1 "a\t\t\t": (0,9,false) */ }
#[test] fn ht_does_not_erase() { /* 10x1 "abcdefghij\r\tX": "abcdefghXj" */ }
#[test] fn ht_marks_a_blank_start_cell() { /* 20x1 "a\tb": cell (0,1) is_tab_start with char ' ', cells 2-7 not;
                                             then "\e[2GX" (Task 2's CHA): printing over (0,1) clears it;
                                             20x1 "ab\r\t": cell (0,0) not marked ('a' is not blank) */ }
#[test] fn cht_and_cbt() { /* 30x1: "\e[2I" -> col 16; "\e[0I" from 0 -> 8; "\e[20G\e[2Z" -> 8; "\e[5G\e[3Z" -> 0 */ }
#[test] fn cbt_clears_pending_wrap() { /* 10x2 "0123456789\e[ZX": text(0) "01234567X9", text(1) "" */ }
#[test] fn hts_and_tbc() { /* 30x1 "\e[3g\e[5G\eH\r\tX" -> X at 4; "\e[9G\e[g\r\tX" -> 16; "\e[9G\e[0g" same;
                              "\e[9G\e[2g\r\tX" -> 8 (unchanged) */ }
#[test] fn huge_counts_of_tabs() { /* 80x1 "\e[65535I" -> col 79; "\e[65535Z" -> col 0; 1x1 both -> col 0 */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt tabs` → compile errors (`set`, `next` ... missing).
- [ ] **Step 3: Implement** `TabStops` (word-wise scans with `trailing_zeros`/`leading_zeros`) and `ops::tabs`.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt tabs` → the 15 new tests pass; name the matched total.
- [ ] **Step 5: Clear the hand-offs** (cases 12, 44, 45, 47-54).
- [ ] **Step 6: Gate and commit:** `feat(jetty-vt): tab stops with xterm's clear-all and resize semantics`.

### Task 6: Character sets

**Files:** modify `src/state/charset.rs`, `src/ops/charset.rs`, `tests/ops/main.rs`; create `tests/ops/charset.rs`.

**Interfaces:**
- Consumes: `Screen { charsets }`; 01's print path calls `Charsets::{is_ascii, translate}`.
- Produces:

```rust
// state/charset.rs (derive Clone, Copy, Debug, Default, PartialEq, Eq on both)
pub(crate) enum Charset { #[default] Ascii, DecSpecialGraphics }
pub(crate) struct Charsets { pub(crate) g: [Charset; 4], pub(crate) gl: u8 }   // 01's fields stay pub(crate): plan 03 sets gl
impl Charsets {
    pub(crate) fn is_ascii(&self) -> bool;                        // the set in GL is Ascii
    pub(crate) fn translate(&self, c: char) -> char;              // DEC Special Graphics for 0x5F..=0x7E, else c
    pub(crate) fn designate(&mut self, slot: usize, set: Charset); // slot 0..=3; others ignored
    pub(crate) fn invoke_into_gl(&mut self, slot: u8);            // 0 (SI) or 1 (SO)
}
// ops/charset.rs (routed): shift_out(ctx), shift_in(ctx), designate(ctx, slot: usize, set: Charset)
```

The table, 0x5F..=0x7E in order: `' ' ◆ ▒ ␉ ␌ ␍ ␊ ° ± ␤ ␋ ┘ ┐ ┌ └ ┼ ⎺ ⎻ ─ ⎼ ⎽ ├ ┤ ┴ ┬ │ ≤ ≥ π ≠ £ ·` (U+0020,
U+25C6, U+2592, U+2409, U+240C, U+240D, U+240A, U+00B0, U+00B1, U+2424, U+240B, U+2518, U+2510, U+250C, U+2514,
U+253C, U+23BA, U+23BB, U+2500, U+23BC, U+23BD, U+251C, U+2524, U+2534, U+252C, U+2502, U+2264, U+2265, U+03C0,
U+2260, U+00A3, U+00B7), a `const [char; 32]`.

- [ ] **Step 1: Write the failing tests**

```rust
// state/charset.rs, in-module
#[test] fn ascii_translates_to_itself() { /* default: is_ascii; translate('q') == 'q' */ }
#[test] fn dec_special_graphics_table() { /* G0 graphics: '_' ' ', '`' '◆', 'a' '▒', 'j' '┘', 'k' '┐', 'l' '┌', 'm' '└',
                                             'n' '┼', 'q' '─', 't' '├', 'u' '┤', 'v' '┴', 'w' '┬', 'x' '│', '~' '·';
                                             'A' 'A', '^' '^', '中' '中' */ }
#[test] fn gl_selects_the_set() { /* designate(1, DEC): is_ascii; invoke_into_gl(1): !is_ascii, 'q' -> '─'; invoke 0: 'q' */ }
// tests/ops/charset.rs
#[test] fn designate_and_shift() { /* 10x1 "\e(0lqk\e(Bq" -> "┌─┐q"; "\e)0\x0eq\x0fq" -> "─q"; "\e*0\e+0q" -> "q" */ }
#[test] fn unsupported_sets_are_consumed() { /* "\e(A#\e(Kq\e-Aq" -> "#qq" */ }
#[test] fn graphics_reach_runs_of_ascii() { /* 20x1 "\e(0" + "qqqqqqqqqq" -> ten '─' */ }
#[test] fn charset_controls_keep_pending_wrap() { /* 5x2 "abcde\x0e\x0f\e(0\e(BX": text(1) "X" */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt charset` → compile errors (`designate`,
  `invoke_into_gl` missing).
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt charset` → the 7 new tests pass; name the matched
  total.
- [ ] **Step 5: Clear the hand-offs** (cases 16-18).
- [ ] **Step 6: Gate and commit:** `feat(jetty-vt): G0-G3, locking shifts and DEC Special Graphics`.

### Task 7: Save and restore the cursor

**Files:** modify `src/ops/cursor.rs`, `tests/ops/main.rs`; create `tests/ops/save.rs`.

**Interfaces:**
- Consumes: `go_to` (Task 2), `Screen { cursor, saved, charsets }`, `SavedCursor { cursor, charsets, origin }`,
  `Modes::{dec, set_dec}` (set directly, so the DECOM hook does not home the cursor), `Charsets::default()`.
- Produces (routed): `save_cursor(ctx)`, `restore_cursor(ctx)`, `save_cursor_sco(ctx, seq)`,
  `restore_cursor_sco(ctx, seq)`.

Save: `saved = Some(SavedCursor { cursor: <copy, with position, pending wrap, pen and erase>, charsets, origin })`
on the active screen. Restore with a save: charsets and origin restored, position through `go_to(origin, row', col)`
(`row'` relative to the top margin when origin is on), then the saved pending wrap, pen and erase. Restore without
one: home `(0,0)`, origin off, pen and erase `StyleId::DEFAULT`, `Charsets::default()`, pending wrap off. The SCO
forms act only when `seq.params.is_empty()`, then exactly as DECSC/DECRC (same slot).

- [ ] **Step 1: Write the failing tests** (`tests/ops/save.rs`)

```rust
#[test] fn decsc_decrc_restore_position_pen_and_wrap() {
    // 10x3 "\e[2;3H\e[1;31m\e7\e[m\e[3;5H\e8X": X at (1,2), bold fg Indexed(1); 5x2 "abcde\e7\e[H\e8X": text(1) "X"
}
#[test] fn decsc_saves_charsets_gl_and_origin() {
    // "\e)0\x0e\e7\x0f\e8q" -> '─'; 10x5 "\e[2;4r\e[?6h\e7\e[?6l\e8": modes().dec(Origin), cursor (1,0)
}
#[test] fn decrc_without_a_save() { /* "\e[1m\e(0\e[?6h\e[2;5H\e8": cursor (0,0), !Origin; then "q": 'q', default style */ }
#[test] fn restore_clamps_into_the_screen() { /* 10x5 "\e[5;10H\e7", resize 5x3, "\e8": cursor (2,4) */ }
#[test] fn sco_forms_share_the_slot_and_need_no_parameters() {
    // "\e[2;3H\e[s\e[H\e[u" -> (1,2); "\e[2;3H\e7\e[H\e[u" -> (1,2); "\e[2;3H\e[1s\e[H\e[u" (nothing saved) -> (0,0);
    // "\e[2;3H\e[s\e[H\e[1u" -> (0,0)
}
#[test] fn decsc_keeps_pending_wrap() { /* 5x2 "abcde\e7X": text(1) "X" */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --test ops save` → 6 FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt --test ops save` → 6 passed, 0 failed.
- [ ] **Step 5: Clear the hand-offs** (cases 1-6, 90-92).
- [ ] **Step 6: Gate and commit:** `feat(jetty-vt): DECSC and DECRC with origin mode, charsets and the pending wrap`.

### Task 8: Index, reverse index and scrolling

**Files:** modify `src/ops/scroll.rs`, `tests/ops/main.rs`; create `tests/ops/scroll.rs`.

**Interfaces:**
- Consumes: `Screen::{linefeed, carriage_return, blank}`, `Grid::{scroll_up, scroll_down}`, `Margins::region`.
- Produces (routed): `index(ctx)` (= `Screen::linefeed`), `newline(ctx)` (linefeed, then carriage return),
  `reverse_index(ctx)` (at `margins.top`: `scroll_down(region, 1, blank)`; else up one unless on row 0; clears the
  pending wrap), `up(ctx, seq)` (SU: `scroll_up(region, n, blank)` with `n = min(value_or(0, 1), region height)`),
  `down(ctx, seq)` (SD likewise with `scroll_down`). SU and SD move no cursor and keep the pending wrap.

- [ ] **Step 1: Write the failing tests** (`tests/ops/scroll.rs`)

```rust
#[test] fn index_scrolls_at_the_bottom_margin() { /* 5x3 "\e[1;2ra\eD\eDb": rows "", " b", ""; history empty */ }
#[test] fn index_and_reverse_index_outside_the_region() {
    // 5x5 "\e[2;3r": from row 4 "\eD" stays on 4, nothing scrolls; from row 0 "\eM" stays on 0, nothing scrolls;
    // from row 4 "\eM" -> row 3
}
#[test] fn nel_returns_and_scrolls() { /* 5x2 "ab\eEc\eEd": rows "c","d"; history ["ab"] */ }
#[test] fn reverse_index_scrolls_the_region_down() { /* 5x4 "a\r\nb\r\nc\r\nd\e[2;3r\e[2;1H\eM": rows "a","","b","d" */ }
#[test] fn su_and_sd_follow_decision_nine() {
    // 5x3 "a\r\nb\r\nc\e[2S": rows "c","",""; history ["a","b"]; 5x4 "a\r\nb\r\nc\r\nd\e[2;3r\e[S": rows "a","c","","d",
    // history empty; "\e[T" on 5x3 "a\r\nb\r\nc": rows "","a","b", history empty
}
#[test] fn scrolled_in_rows_take_the_background() { /* 5x2 "a\e[41m\e[T": style(0,0).bg == Indexed(1); "\e[S" likewise row 1 */ }
#[test] fn scroll_pending_wrap() { /* 5x3 after "\e[2;1Habcde": "\eD", "\eE", "\eM" clear it; "\e[S", "\e[T" keep it */ }
#[test] fn huge_counts_scroll_the_region_once() { /* 80x24 with 24 rows of text, "\e[65535S": 24 history rows, screen
                                                    blank; "\e[65535T" blank; 1x1 both: no panic */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --test ops scroll` → 8 FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt --test ops scroll` → 8 passed, 0 failed.
- [ ] **Step 5: Clear the hand-offs** (cases 8-11, 94-99).
- [ ] **Step 6: Gate and commit:** `feat(jetty-vt): IND, NEL, RI, SU and SD inside the scroll region`.

### Task 9: Erase in display, erase in line, erase characters

**Files:** modify `src/ops/erase.rs` (with an in-module test), `tests/ops/main.rs`; create `tests/ops/erase.rs`.

**Interfaces:**
- Consumes: `Grid::{row_mut, clear_wide_pair, size}`, `Row::{fill, set_wraps, cells}`, `Screen::blank`.
- Produces (routed): `erase_below(ctx)` (ED 0), `erase_above(ctx)` (ED 1), `erase_line(ctx, seq)` (EL 0/1/2; other
  values do nothing), `erase_chars(ctx, seq)` (ECH, `value_or(0, 1)` clamped to the columns left); private
  `fn erase_cells(screen: &mut Screen, row: u16, cols: Range<u16>)`: `clear_wide_pair` at `cols.start` and at
  `cols.end - 1`, `fill` with `blank()`, and `set_wraps(false)` when `cols.end` is the column count (§ Wraps flag).
  Pending wrap per § Pending-wrap rule.

- [ ] **Step 1: Write the failing tests**

```rust
// ops/erase.rs, in-module: State::new(Config::new(Size::new(5, 3))), a Ctx over a Vec<Event>
#[test] fn erase_keeps_shell_marks() { /* row 1 set_marks(MarkKinds::PROMPT); cursor (0,0); erase_below, erase_line
                                          (EL 2 on row 1): row 1 marks() == PROMPT */ }
// tests/ops/erase.rs
#[test] fn ed0_and_ed1() { /* 5x3 "aaaaa\r\nbbbbb\r\nccccc\e[2;3H": "\e[J" -> "aaaaa","bb",""; same start "\e[1J" -> "","   bb","ccccc" */ }
#[test] fn el_variants() { /* 10x1 "abcdefgh\e[4G": "\e[K" -> "abc"; "\e[1K" -> "    efgh"; "\e[2K" -> ""; "\e[3K" -> unchanged */ }
#[test] fn ech_erases_in_place() { /* 10x1 "abcdefgh\e[3G\e[3X" -> "ab   fgh", cursor (0,2); "\e[0X" erases one;
                                      5x2 "abcde\r\nfg\e[1;3H\e[99X" -> "ab","fg" */ }
#[test] fn erase_uses_the_background_only() { /* 5x1 "abc\e[1;4;41m\e[1G\e[K": style(0,0) == Style { bg: Indexed(1), ..default } */ }
#[test] fn erase_repairs_wide_pairs_at_both_ends() {
    // 10x1 "a中b\e[3G\e[K": cell(0,1) ' ' Narrow; 6x1 "ab中cd\e[2G\e[2X": cell(0,3) ' ' Narrow, text "a   cd";
    // 6x1 "a中bcd\e[2G\e[1K": cell(0,2) ' ' Narrow (EL 1 ends on the head), text "   bcd"
}
#[test] fn erase_clears_soft_wrap_with_the_last_column() {
    // each on a fresh 5x3 "abcdefg" (row 0 wraps): "\e[1;3H\e[K" -> row 0 !wraps; "\e[1;3H\e[1X" -> wraps kept;
    // "\e[1;5H\e[X" -> !wraps; "\e[2;1H\e[1J" -> row 0 !wraps
}
#[test] fn erase_pending_wrap() { /* 5x2 "abcde" then: "\e[J" and "\e[K" and "\e[X" clear it (text(0) "abcd", pending
                                     false); "\e[1J", "\e[1K", "\e[2K" keep it */ }
#[test] fn erase_damages_only_erased_rows() {
    // 10x3 "a\r\nb\r\nc", take_damage, "\e[2;1H\e[K": damage rows [1]; take, "\e[J" (cursor on row 1): rows [1, 2]
}
#[test] fn huge_counts_erase_to_the_end() { /* 80x1 80 x 'x' then "\e[5G\e[65535X": text "xxxx"; 1x1 "x\e[65535X": text "" */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt erase` → the 10 new tests FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt erase` → the 10 new tests pass; name the matched
  total.
- [ ] **Step 5: Clear the hand-offs** (cases 55-65, and `ed1_cursor_row1_clears_row0`).
- [ ] **Step 6: Gate and commit:** `feat(jetty-vt): ED 0/1, EL and ECH with background erase and wide-pair repair`.

### Task 10: Insert and delete, insert mode, REP, DECALN

**Files:** modify `src/ops/edit.rs`, `tests/ops/main.rs`; create `tests/ops/edit.rs`.

**Interfaces:**
- Consumes: `go_to` (Task 2), `Grid::{row_mut, clear_wide_pair, scroll_up, scroll_down, size}`,
  `Row::{insert_cells, delete_cells, fill, set_wraps, cells}`, `Screen::blank`, `ops::print::print`,
  `width::{width, Width}`, `State::last_printed`, `Modes::set_dec`, `StyleId::DEFAULT`.
- Produces (routed): `insert_chars(ctx, seq)`, `delete_chars(ctx, seq)`, `insert_lines(ctx, seq)`,
  `delete_lines(ctx, seq)`, `repeat(ctx, seq)`, `alignment_test(ctx)`; 01's hooks
  `make_room(screen: &mut Screen, cells: u16)` and `note_control(state: &mut State)`; private
  `fn insert_blanks(screen: &mut Screen, n: u16)`: if the cursor cell is a spacer, `clear_wide_pair` at the cursor
  (its head becomes a blank) and `fill` the cursor cell with `blank()`; `insert_cells(col, n, blank)`; if the last
  cell is now a wide head, `fill` it with `blank()`.

Rules: ICH = `insert_blanks(min(n, cols - col))`, clears the pending wrap. DCH: `n = min(n, cols - col)`;
`clear_wide_pair` at `col` and at `col + n - 1`; `delete_cells(col, n, blank)`; clears the pending wrap. IL/DL: only
when `top <= row <= bottom`: `n = min(n, bottom - row + 1)`, `scroll_down(row..=bottom, n, blank)` /
`scroll_up(row..=bottom, n, blank)`, column 0, pending wrap cleared (DL at row 0 with full margins goes into history,
D2). `make_room(screen, cells)` = `insert_blanks(cells)`. `note_control(state)` sets `last_printed = None`. REP: if
`last_printed` is `Some(c)` with `width(c)` Narrow or Wide, `print(state, c)` `value_or(0, 1)` times; then
`last_printed = None`. DECALN: origin off (`set_dec`), pen and erase `DEFAULT`, margins the whole screen, every row
filled with `Cell::new('E', StyleId::DEFAULT)` and `set_wraps(false)`, cursor `(0,0)`, pending wrap off.

- [ ] **Step 1: Write the failing tests** (`tests/ops/edit.rs`)

```rust
#[test] fn ich_and_dch_shift_and_clamp() { /* 6x1 "abcdef\e[3G\e[2@" -> "ab  cd" cursor (0,2); "abcdefghij" on 10x2
                                              "\e[1;8H\e[5P" -> "abcdefg"; "\e[1G\e[0P" deletes one */ }
#[test] fn ich_and_dch_repair_wide_pairs() {
    // 5x1 "abc中\e[1G\e[@" -> " abc", cell(0,4) ' ' Narrow;
    // 6x1 "a中bcd\e[3G\e[P" (cursor on the spacer) and "a中bcd\e[2G\e[P" (cursor on the head) -> cells
    // [a, ' ', b, c, d, ' '], every one Narrow, text "a bcd";
    // 6x1 "a中bcd\e[3G\e[@" (insert on the spacer) -> cells [a, ' ', ' ', b, c, d], every one Narrow
}
#[test] fn insert_mode_repairs_a_wide_char_pushed_off() { /* 5x1 "abc中\e[1G\e[4hX" -> "Xabc", cell(0,4) ' ' Narrow */ }
#[test] fn insert_mode_inserts_and_drops() { /* 6x1 "abcd\e[1G\e[4hXY" -> "XYabcd"; 5x1 "abcde\e[1G\e[4hX" -> "Xabcd";
                                                5x1 "ab\e[1G\e[4h中" -> "中ab" (two cells made) */ }
#[test] fn il_dl_in_the_region() { /* 5x5 rows a..e "\e[2;4r\e[2;3H\e[2L" -> "a","","","b","e", cursor (1,0);
                                      same start "\e[2M" -> "a","d","","","e" */ }
#[test] fn il_dl_outside_the_region_do_nothing() { /* 5x4 rows a..d "\e[1;2r\e[4;3H": "\e[L" and "\e[M" leave rows and
                                                      cursor (3,2), pending wrap kept */ }
#[test] fn dl_at_the_top_of_a_full_screen_region_pushes_history() { /* 5x3 rows a,b,c "\e[H\e[M": rows "b","c","";
                                                                       history ["a"] (D2) */ }
#[test] fn new_cells_and_rows_take_the_background() { /* 6x2 "abc\e[1;44m\e[1G\e[@\e[P\e[L": style(0,0) bg Indexed(4),
                                                         attrs empty; style(0,5) likewise */ }
#[test] fn rep_repeats_only_right_after_printing() {
    // 10x1: "a\e[3b" -> "aaaa"; "a\e[2b\r\e[3bX" -> "Xaa"; "ab\e[b\e[1m\e[3b" -> "abb"; "a\e[2b\e[2b" -> "aaa";
    // "中\e[2b" -> "中中中"; "\e[3b" (nothing printed) -> ""
}
#[test] fn rep_repeats_the_last_char_of_an_ascii_run() { /* 10x1 "abc\e[2b" -> "abccc" (01's bulk path sets last_printed) */ }
#[test] fn rep_uses_the_current_charset() { /* 10x1 "\e(0q\e[2b" -> "───" */ }
#[test] fn decaln_fills_and_resets() {
    // 3x3 "\e[2;3r\e[?6h\e[1m\e[2;2H\e#8": rows "EEE" x3, cursor (0,0), !Origin; "X" -> default style;
    // "\e[3;1H\n" scrolls the whole screen (history ["XEE"])
}
#[test] fn edit_pending_wrap() { /* 5x3 after "\e[2;1Habcde": "\e[@", "\e[P", "\e[L", "\e[M" clear it; "\e#8" clears it */ }
#[test] fn huge_counts_edit_within_bounds() {
    // 80x24 and 1x1: "\e[65535@", "\e[65535P", "\e[65535L", "\e[65535M": no panic, rows keep their width;
    // 80x24 "a\e[65535b": 65,536 'a' printed: text(22) is 80 'a', text(23) is 16 'a', cursor (23,16)
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --test ops edit` → 14 FAIL. If
  `rep_repeats_the_last_char_of_an_ascii_run` is the only one still failing after Step 3, 01's `print_ascii` does
  not set `last_printed`: stop and report (01's file).
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt --test ops edit` → 14 passed, 0 failed.
- [ ] **Step 5: Clear the hand-offs** (cases 7, 67-73, 75-77, 79-88, and `dch_past_right_edge`). After this step
  `grep -c 'engine = "jetty-vt"' tools/vt-diff/corpus/known-failures.toml` counts only other plans' hand-offs, and
  `grep 'plan 02' tools/vt-diff/corpus/known-failures.toml` prints nothing.
- [ ] **Step 6: Gate and commit:** `feat(jetty-vt): ICH, DCH, IL, DL, insert mode, REP and DECALN`.

### Task 11: Architecture doc and closing

**Files:** modify `docs/engineering/jetty-vt.md`; append to this plan.

- [ ] **Step 1: Write the 02 section of `docs/engineering/jetty-vt.md`** (at most 3 KB, after 01's module text):
  the seven `ops` modules and two `state` modules with one line of responsibility each; how an operation changes the
  screen (only through `Grid`/`Row` primitives; blanks are `Screen::blank()`, the pen's background); the wide-pair
  repair rule at the ends of every erased, inserted or deleted span; the pending-wrap rule (link to this plan's table
  rather than copying it); `go_to` and origin mode; style storage (interning, the collection trigger, the roots, and
  the rule that any new holder of a `StyleId` joins the roots, D4); tab stops as xterm's fixed array; `note_control`
  and REP. `wc -c docs/engineering/jetty-vt.md` before and after; the difference is under 3,100 bytes.
- [ ] **Step 2: Check the layering.** `grep -rnE 'crate::(state|ops|dispatch|parser|input|query|terminal)'
  crates/jetty-vt/src/grid` and `grep -rnE 'crate::(ops|dispatch|parser|input|query|terminal)'
  crates/jetty-vt/src/state` print nothing; `grep -rn 'Body: plan 02' crates/jetty-vt/src` prints nothing; `grep -rn
  'reason = "body: plan 02"' crates/jetty-vt/src` prints nothing; `wc -l crates/jetty-vt/src/ops/*.rs
  crates/jetty-vt/src/state/{tabs,charset}.rs crates/jetty-vt/src/grid/style.rs`: any file past 400 lines is split by
  responsibility into a private submodule (gate again).
- [ ] **Step 3: Final run.** `scripts/check.sh` → name the total; `cargo test -p jetty-vt` and `cargo test -p vt-diff`
  counts; `cargo run -p vt-diff -- conformance | tail -1`; `wc -l < tools/vt-diff/corpus/uncovered.txt` (U − 60).
- [ ] **Step 4: Commit the doc:** `docs(jetty-vt): grid operations, style storage and tab stops` (stage
  `docs/engineering/jetty-vt.md`).
- [ ] **Step 5: Append "Rulings for review"** to this plan (design §6.1): one row per case of Task 1 with its expected
  value, principle and deciding quote(s), then the rulings of § Rules this plan implements with their quotes, and
  "Deviations from this plan" (every source that changed a proposed value, every test count that differed, anything
  else done differently). Commit `docs(plans): jetty-vt 02 rulings and deviations` (stage this plan's file).
- [ ] **Step 6: Report:** commit shas, test counts by crate, the conformance summary line, the `uncovered.txt` count,
  the deviations D1-D6 restated for the owner, and the ruling list. The branch is not landed.


## Rulings for review

Each row is one case of Task 1 (`tools/vt-diff/corpus/02-*.toml`, 124 cases). The expected value is a ruling under design §6.1; the principle is the §6.1 number; the quotes are every source entry of the case, in file order (the deciding one for each asserted field is among them). One case, `csi_s_with_a_parameter_does_not_save`, stays a known `jetty-vt` failure (R1).

### 02-cursor.toml

| Case | Expected | P | Source quotes |
|---|---|---|---|
| `cud_stops_at_the_bottom_margin` | screen ["", "", "", "X", "", ""]; cursor [3, 1] | 2 | VT510 RM, CUD (https://vt100.net/docs/vt510-rm/CUD.html): "The cursor stops at the bottom margin. If the cursor is already below the bottom margin, then the cursor stops at the bottom line."<br>xterm cursor.c, CursorDown() (line 248): 'Won't pass bottom margin or bottom of screen. ... max = (screen->cur_row > screen->bot_marg ? screen->max_row : screen->bot_marg); if (next > max) next = max; ... set_cur_row(screen, next); ResetWrap(screen);'<br>xterm charproc.c, case CASE_CUD (line 3978): 'CursorDown(screen, one_if_default(0));' |
| `cud_below_the_bottom_margin_stops_at_the_last_line` | screen ["", "", "", "", "", "X"]; cursor [5, 1] | 2 | VT510 RM, CUD (https://vt100.net/docs/vt510-rm/CUD.html): "The cursor stops at the bottom margin. If the cursor is already below the bottom margin, then the cursor stops at the bottom line."<br>xterm cursor.c, CursorDown() (line 248): 'Won't pass bottom margin or bottom of screen. ... max = (screen->cur_row > screen->bot_marg ? screen->max_row : screen->bot_marg); if (next > max) next = max; ... set_cur_row(screen, next); ResetWrap(screen);' |
| `vpr_passes_the_bottom_margin` | screen ["", "", "", "", "", "X"]; cursor [5, 1] | 2 | VT510 RM, VPR (https://vt100.net/docs/vt510-rm/VPR.html): "If an attempt is made to move the active position below the last line, the active position stops at the last line."<br>xterm charproc.c, case CASE_VPR (line 4017): 'CursorSet(screen, CursorRow(xw) + one_if_default(0), CursorCol(xw), xw->flags);'<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps e Line Position Relative [rows] (default = [row+1,column]) (VPR)."<br>xterm cursor.c, CursorSet() (line 90): 'use_row = (use_row < 0 ? 0 : use_row); set_cur_row(screen, (use_row <= max_row ? use_row : max_row)); ResetWrap(screen);' |
| `cuf_stops_at_the_last_column` | screen ["ab  X"]; cursor [0, 4]; pending_wrap true | 2 | VT510 RM, CUF (https://vt100.net/docs/vt510-rm/CUF.html): "The cursor stops at the right border of the page."<br>xterm cursor.c, CursorForward() (line 208): 'moves the cursor forward n, no wraparound ... if (next > max) next = max; set_cur_col(screen, next); ... ResetWrap(screen); }'<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps C Cursor Forward Ps Times (default = 1) (CUF)." |
| `cuf_clears_pending_wrap` | screen ["abcdX", ""]; cursor [0, 4] | 1 | xterm cursor.c, CursorForward() (line 208): 'moves the cursor forward n, no wraparound ... if (next > max) next = max; set_cur_col(screen, next); ... ResetWrap(screen); }'<br>xterm ptyx.h, ResetWrap (line 3281): '#define ResetWrap(screen) \ (screen)->do_wrap = False' |
| `cuf_and_hpr_move_right` | screen ["ab  X  Y"]; cursor [0, 8] | 2 | VT510 RM, HPR (https://vt100.net/docs/vt510-rm/HPR.html): "HPR causes the active position to be moved to the n-th following horizontal position of the active line."<br>xterm charproc.c, case CASE_HPR (line 4026): 'CursorSet(screen, CursorRow(xw), CursorCol(xw) + one_if_default(0), xw->flags);'<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps a Character Position Relative [columns] (default = [row,col+1]) (HPR)."<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps C Cursor Forward Ps Times (default = 1) (CUF)." |
| `cub_stops_at_column_zero` | screen ["Xbc"]; cursor [0, 1] | 2 | VT510 RM, CUB (https://vt100.net/docs/vt510-rm/CUB.html): "The cursor stops at the left border of the page."<br>xterm cursor.c, CursorBack() (line 147): 'if the cursor is already before the left-margin, we have to let it go ... } else if (!rev) { col = left; break; } ... do_xevents(xw); ResetWrap(screen); }'<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps D Cursor Backward Ps Times (default = 1) (CUB)." |
| `cub_clears_pending_wrap` | screen ["abcXe", ""]; cursor [0, 4]; pending_wrap false | 1 | xterm cursor.c, CursorBack() (line 147): 'if the cursor is already before the left-margin, we have to let it go ... } else if (!rev) { col = left; break; } ... do_xevents(xw); ResetWrap(screen); }'<br>xterm ptyx.h, ResetWrap (line 3281): '#define ResetWrap(screen) \ (screen)->do_wrap = False' |
| `cnl_cpl_go_to_column_zero` | screen ["ab", "d", "c", ""]; cursor [1, 1] | 2 | VT510 RM, CNL (https://vt100.net/docs/vt510-rm/CNL.html): "The active position is moved to the first character of the n-th following line."<br>VT510 RM, CPL (https://vt100.net/docs/vt510-rm/CPL.html): "The active position is moved to the first character of the n-th preceding line."<br>xterm cursor.c, CursorNextLine() (line 543): 'Move the cursor to the first column of the n-th next line. ... CursorDown(screen, count < 1 ? 1 : count); CarriageReturn(xw);'<br>xterm cursor.c, CursorPrevLine() (line 555): 'Move the cursor to the first column of the n-th previous line. ... CursorUp(screen, count < 1 ? 1 : count); CarriageReturn(xw);' |
| `cnl_stops_at_the_bottom_margin` | screen ["", "", "X", "", ""]; cursor [2, 1] | 1 | xterm cursor.c, CursorNextLine() (line 543): 'Move the cursor to the first column of the n-th next line. ... CursorDown(screen, count < 1 ? 1 : count); CarriageReturn(xw);'<br>xterm cursor.c, CursorDown() (line 248): 'Won't pass bottom margin or bottom of screen. ... max = (screen->cur_row > screen->bot_marg ? screen->max_row : screen->bot_marg); if (next > max) next = max; ... set_cur_row(screen, next); ResetWrap(screen);' |
| `cha_hpa_set_the_column` | screen ["abXdef Y"]; cursor [0, 8] | 2 | VT510 RM, CHA (https://vt100.net/docs/vt510-rm/CHA.html): "The active position is moved to the n-th character position of the active line."<br>VT510 RM, HPA (https://vt100.net/docs/vt510-rm/HPA.html): "If an attempt is made to move the active position past the last position on the line, then the active position stops at the last position on the line."<br>xterm charproc.c, case CASE_HPA (line 4011): 'CursorSet(screen, CursorRow(xw), one_if_default(0) - 1, xw->flags);'<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps G Cursor Character Absolute [column] (default = [row,1]) (CHA)."<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps ` Character Position Absolute [column] (default = [row,1]) (HPA)." |
| `cha_clamps_to_the_last_column` | screen ["    X"]; cursor [0, 4]; pending_wrap true | 2 | VT510 RM, HPA (https://vt100.net/docs/vt510-rm/HPA.html): "If an attempt is made to move the active position past the last position on the line, then the active position stops at the last position on the line."<br>xterm cursor.c, CursorSet() (line 90): 'use_row = (use_row < 0 ? 0 : use_row); set_cur_row(screen, (use_row <= max_row ? use_row : max_row)); ResetWrap(screen);' |
| `vpa_keeps_the_column` | screen ["abc", "", "   X", ""]; cursor [2, 4] | 2 | VT510 RM, VPA (https://vt100.net/docs/vt510-rm/VPA.html): "VPA causes the active position to be moved to the corresponding horizontal position at vertical position Pn."<br>xterm charproc.c, case CASE_VPA (line 4005): 'CursorSet(screen, one_if_default(0) - 1, CursorCol(xw), xw->flags);'<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps d Line Position Absolute [row] (default = [1,column]) (VPA)." |
| `vpa_is_origin_relative` | screen ["", "", "X", "", ""]; cursor [2, 1] | 2 | VT510 RM, DECOM (https://vt100.net/docs/vt510-rm/DECOM.html): "When DECOM is set, the home cursor position is at the upper-left corner of the screen, within the margins. The starting point for line numbers depends on the current top margin setting. The cursor cannot move outside of the margins."<br>xterm charproc.c, case CASE_VPA (line 4005): 'CursorSet(screen, one_if_default(0) - 1, CursorCol(xw), xw->flags);'<br>xterm cursor.c, CursorSet(), origin mode (line 86): 'if (flags & ORIGIN) { use_row += screen->top_marg; max_row = screen->bot_marg; }' |
| `cup_is_origin_relative_and_clamped` | screen ["", "", "", "        X", ""]; cursor [3, 9] | 2 | VT510 RM, CUP (https://vt100.net/docs/vt510-rm/CUP.html): "If Pl is 0 or 1, then the cursor moves to line 1."<br>VT510 RM, HVP (https://vt100.net/docs/vt510-rm/HVP.html): "This control function works the same as the cursor position (CUP) function."<br>VT510 RM, DECOM (https://vt100.net/docs/vt510-rm/DECOM.html): "When DECOM is set, the home cursor position is at the upper-left corner of the screen, within the margins. The starting point for line numbers depends on the current top margin setting. The cursor cannot move outside of the margins."<br>xterm cursor.c, CursorSet(), origin mode (line 86): 'if (flags & ORIGIN) { use_row += screen->top_marg; max_row = screen->bot_marg; }'<br>xterm cursor.c, CursorSet() (line 90): 'use_row = (use_row < 0 ? 0 : use_row); set_cur_row(screen, (use_row <= max_row ? use_row : max_row)); ResetWrap(screen);' |
| `hvp_moves_like_cup` | screen ["Y", "   X", ""]; cursor [0, 1] | 2 | VT510 RM, HVP (https://vt100.net/docs/vt510-rm/HVP.html): "This control function works the same as the cursor position (CUP) function."<br>VT510 RM, HVP (https://vt100.net/docs/vt510-rm/HVP.html): "If Pl or Pc is not selected or selected as 0, then the cursor moves to the first line or column, respectively." |
| `cup_zero_parameters_mean_one` | screen ["abY", "X", ""]; cursor [0, 3] | 2 | VT510 RM, CUP (https://vt100.net/docs/vt510-rm/CUP.html): "If Pl is 0 or 1, then the cursor moves to line 1."<br>VT510 RM, CUP (https://vt100.net/docs/vt510-rm/CUP.html): "If Pc is 0 or 1, then the cursor moves to column 1."<br>VT510 RM, HVP (https://vt100.net/docs/vt510-rm/HVP.html): "If Pl or Pc is not selected or selected as 0, then the cursor moves to the first line or column, respectively."<br>xterm charproc.c, case CASE_CUP (line 3999): 'CursorSet(screen, one_if_default(0) - 1, one_if_default(1) - 1, xw->flags);' |
| `decom_set_homes_to_the_top_margin` | screen ["", "X", "", "", ""]; cursor [1, 1] | 2 | VT100 User Guide, chapter 3, DECOM: Origin Mode (https://vt100.net/docs/vt100-ug/chapter3.html): "The reset state causes the origin to be at the upper-left character position on the screen."<br>VT510 RM, DECOM (https://vt100.net/docs/vt510-rm/DECOM.html): "When DECOM is set, the home cursor position is at the upper-left corner of the screen, within the margins. The starting point for line numbers depends on the current top margin setting. The cursor cannot move outside of the margins."<br>xterm charproc.c, dpmodes() case srm_DECOM (line 7692): '(*func) (&xw->flags, ORIGIN); CursorSet(screen, 0, 0, xw->flags);' |
| `decstbm_rejects_top_not_above_bottom` | screen ["", "X", " Y"]; cursor [2, 2] | 2 | VT510 RM, DECSTBM (https://vt100.net/docs/vt510-rm/DECSTBM.html): "The value of the top margin ( Pt ) must be less than the bottom margin ( Pb ). The maximum size of the scrolling region is the page size. DECSTBM moves the cursor to column 1, line 1 of the page."<br>xterm charproc.c, case CASE_DECSTBM (line 4830): 'if (nparam < 2 \|\| (bot = GetParam(1)) == DEFAULT \|\| bot > MaxRows(screen) \|\| bot == 0) bot = MaxRows(screen); if (bot > top) { ScrollJump(xw, screen->scroll_amt); set_tb_margins(screen, top - 1, bot - 1); CursorSet(screen, 0, 0, xw->flags); }' |
| `decstbm_without_parameters_selects_the_whole_screen` | screen ["b", "cy", "d"]; cursor [2, 1]; scrollback ["a"] | 2 | VT510 RM, DECSTBM (https://vt100.net/docs/vt510-rm/DECSTBM.html): "The value of the top margin ( Pt ) must be less than the bottom margin ( Pb ). The maximum size of the scrolling region is the page size. DECSTBM moves the cursor to column 1, line 1 of the page."<br>VT510 RM, DECSTBM (https://vt100.net/docs/vt510-rm/DECSTBM.html): "Default: Margins are at the page limits."<br>xterm charproc.c, case CASE_DECSTBM (line 4830): 'if (nparam < 2 \|\| (bot = GetParam(1)) == DEFAULT \|\| bot > MaxRows(screen) \|\| bot == 0) bot = MaxRows(screen); if (bot > top) { ScrollJump(xw, screen->scroll_amt); set_tb_margins(screen, top - 1, bot - 1); CursorSet(screen, 0, 0, xw->flags); }' |
| `decstbm_homes_to_the_margin_in_origin_mode` | screen ["", "X", "", "", ""]; cursor [1, 1] | 1 | VT510 RM, DECOM (https://vt100.net/docs/vt510-rm/DECOM.html): "When DECOM is set, the home cursor position is at the upper-left corner of the screen, within the margins. The starting point for line numbers depends on the current top margin setting. The cursor cannot move outside of the margins."<br>xterm charproc.c, case CASE_DECSTBM (line 4830): 'if (nparam < 2 \|\| (bot = GetParam(1)) == DEFAULT \|\| bot > MaxRows(screen) \|\| bot == 0) bot = MaxRows(screen); if (bot > top) { ScrollJump(xw, screen->scroll_amt); set_tb_margins(screen, top - 1, bot - 1); CursorSet(screen, 0, 0, xw->flags); }' |
| `lf_below_the_region_stops_at_the_last_row` | screen ["", "", "", "ab"]; cursor [3, 2]; scrollback [] | 2 | xterm cursor.c, xtermIndex() (line 297): 'indexing when below scrolling region is cursor down. ... if (screen->cur_row > screen->bot_marg \|\| screen->cur_row + amount <= screen->bot_marg ... CursorDown(screen, j = screen->bot_marg - screen->cur_row); xtermScroll(xw, amount - j);'<br>xterm charproc.c, case CASE_VMOT (line 3795): 'xtermIndex(xw, 1); if (xw->flags & LINEFEED) CarriageReturn(xw);' |

### 02-edit.toml

| Case | Expected | P | Source quotes |
|---|---|---|---|
| `ich_inserts_blanks_and_drops_off_the_edge` | screen ["ab  cd"]; cursor [0, 2] | 2 | VT510 RM, ICH (https://vt100.net/docs/vt510-rm/ICH.html): "Text between the cursor and right margin moves to the right. Characters scrolled past the right margin are lost."<br>xterm charproc.c, case CASE_ICH (line 3966): 'InsertChar(xw, (unsigned) one_if_default(0));'<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps @ Insert Ps (Blank) Character(s) (default = 1) (ICH)."<br>xterm util.c, InsertChar() (line 1889): 'Insert 'amount' blanks at the cursor's position, no wraparound ... ResetWrap(screen); limit = (unsigned) (right + 1 - screen->cur_col); if (amount > limit) amount = limit;' |
| `ich_blanks_take_only_the_background` | screen [" abc"]; cursor [0, 0]; cells [{"row": 0, "col": 0, "attrs": [], "bg": "4"}] | 1 | xterm terminfo source (xterm-basic, which xterm-256color reaches through xterm-new and xterm+nofkeys, line 1202): 'bce,'<br>xterm util.c, ClearCurBackground() (line 5947): 'Using the "current" SGR background, clear a rectangle.'<br>xterm screen.c, ClearCells() (line 863): 'flags = (int) ((unsigned) flags \| TERM_COLOR_FLAGS(xw)); ... CellColor p = xtermColorPair(xw);' |
| `ich_repairs_a_wide_char_pushed_off_the_edge` | screen [" abc"]; cursor [0, 0]; cells [{"row": 0, "col": 4, "kind": "narrow"}] | 1 | VT510 RM, ICH (https://vt100.net/docs/vt510-rm/ICH.html): "Text between the cursor and right margin moves to the right. Characters scrolled past the right margin are lost."<br>xterm util.c, InsertChar(), wide characters (line 1941): 'If we shift part of a multi-column character, fill the rest of it with blanks. Do similar repair for the text which will be shifted into the right-margin.'<br>xterm util.c, DamagedCells() (line 171): 'We will modify the 'n' cells beginning at the current position. Some of those cells may be part of multi-column characters, including carryover from the left. Find the limits of the multi-column characters that we should fill with blanks, return true if filling is needed.' |
| `dch_fills_with_the_background` | screen ["cdef"]; cursor [0, 0]; cells [{"row": 0, "col": 4, "bg": "4"}, {"row": 0, "col": 5, "bg": "4"}] | 1 | xterm terminfo source (xterm-basic, which xterm-256color reaches through xterm-new and xterm+nofkeys, line 1202): 'bce,'<br>xterm util.c, ClearCurBackground() (line 5947): 'Using the "current" SGR background, clear a rectangle.'<br>xterm screen.c, ClearCells() (line 863): 'flags = (int) ((unsigned) flags \| TERM_COLOR_FLAGS(xw)); ... CellColor p = xtermColorPair(xw);' |
| `dch_repairs_a_split_wide_char` | screen ["a bcd"]; cursor [0, 2]; cells [{"row": 0, "col": 1, "kind": "narrow"}] | 1 | VT510 RM, DCH (https://vt100.net/docs/vt510-rm/DCH.html): "If Pn is greater than the number of characters between the cursor and the right margin, then DCH only deletes the remaining characters."<br>xterm util.c, DeleteChar(), wide characters (line 2040): 'If we delete part of a multi-column character, fill the rest of it with blanks.'<br>xterm util.c, DamagedCells() (line 171): 'We will modify the 'n' cells beginning at the current position. Some of those cells may be part of multi-column characters, including carryover from the left. Find the limits of the multi-column characters that we should fill with blanks, return true if filling is needed.' |
| `il_inserts_lines_at_column_zero` | screen ["a", "", "b", "c"]; cursor [1, 0] | 1 | VT510 RM, IL (https://vt100.net/docs/vt510-rm/IL.html): "As lines are inserted, lines below the cursor and in the scrolling region move down. Lines scrolled off the page are lost. IL has no effect outside the page margins."<br>xterm util.c, InsertLine() (line 1648): 'if (!ScrnIsRowInMargins(screen, screen->cur_row) \|\| screen->cur_col < left \|\| screen->cur_col > right) return; ... set_cur_col(screen, ScrnLeftMargin(xw)); if (amount > (i = screen->bot_marg - screen->cur_row + 1)) amount = i;'<br>xterm charproc.c, case CASE_IL (line 4065): 'InsertLine(xw, one_if_default(0));' |
| `il_in_a_region_drops_lines_at_the_bottom_margin` | screen ["a", "", "", "b", "e"]; cursor [1, 0] | 2 | VT510 RM, IL (https://vt100.net/docs/vt510-rm/IL.html): "As lines are inserted, lines below the cursor and in the scrolling region move down. Lines scrolled off the page are lost. IL has no effect outside the page margins."<br>xterm util.c, InsertLine() (line 1648): 'if (!ScrnIsRowInMargins(screen, screen->cur_row) \|\| screen->cur_col < left \|\| screen->cur_col > right) return; ... set_cur_col(screen, ScrnLeftMargin(xw)); if (amount > (i = screen->bot_marg - screen->cur_row + 1)) amount = i;'<br>xterm util.c, InsertLine(), ResetWrap (line 1672): 'ResetWrap(screen); if (scroll_full_line) { ScrnInsertLine(xw, screen->visbuf, screen->bot_marg, screen->cur_row, (unsigned) amount);' |
| `il_outside_the_region_does_nothing` | screen ["a", "b", "c", "d"]; cursor [3, 2] | 2 | VT510 RM, IL (https://vt100.net/docs/vt510-rm/IL.html): "As lines are inserted, lines below the cursor and in the scrolling region move down. Lines scrolled off the page are lost. IL has no effect outside the page margins."<br>xterm util.c, InsertLine() (line 1648): 'if (!ScrnIsRowInMargins(screen, screen->cur_row) \|\| screen->cur_col < left \|\| screen->cur_col > right) return; ... set_cur_col(screen, ScrnLeftMargin(xw)); if (amount > (i = screen->bot_marg - screen->cur_row + 1)) amount = i;' |
| `il_blanks_take_only_the_background` | screen ["", "ab"]; cursor [0, 0]; cells [{"row": 0, "col": 0, "attrs": [], "bg": "1"}] | 1 | xterm terminfo source (xterm-basic, which xterm-256color reaches through xterm-new and xterm+nofkeys, line 1202): 'bce,'<br>xterm screen.c, ScrnClearLines() (line 1089): 'ScrnClearLines(XtermWidget xw, ScrnBuf sb, int where, unsigned n, unsigned size) ... memset(work->charData, 0, clearSize * sizeof(CharData)); if (TERM_COLOR_FLAGS(xw)) { FillIAttr(work->attribs, flags, (size_t) clearSize); ... CellColor p = xtermColorPair(xw);'<br>xterm util.c, InsertLine(), ResetWrap (line 1672): 'ResetWrap(screen); if (scroll_full_line) { ScrnInsertLine(xw, screen->visbuf, screen->bot_marg, screen->cur_row, (unsigned) amount);' |
| `dl_deletes_lines_at_column_zero` | screen ["a", "c", "d", ""]; cursor [1, 0] | 1 | VT510 RM, DL (https://vt100.net/docs/vt510-rm/DL.html): "As lines are deleted, lines below the cursor and in the scrolling region move up."<br>xterm util.c, DeleteLine() (line 1759): 'if (!ScrnIsRowInMargins(screen, screen->cur_row) \|\| !ScrnIsColInMargins(screen, screen->cur_col)) return; ... set_cur_col(screen, ScrnLeftMargin(xw)); if (amount > (i = screen->bot_marg - screen->cur_row + 1)) amount = i;'<br>xterm charproc.c, case CASE_DL (line 4071): 'DeleteLine(xw, one_if_default(0), True);' |
| `dl_in_a_region` | screen ["a", "d", "", "", "e"]; cursor [1, 0] | 2 | VT510 RM, DL (https://vt100.net/docs/vt510-rm/DL.html): "As lines are deleted, lines below the cursor and in the scrolling region move up."<br>VT510 RM, DL (https://vt100.net/docs/vt510-rm/DL.html): "The terminal adds blank lines with no visual character attributes at the bottom of the scrolling region."<br>xterm util.c, DeleteLine() (line 1759): 'if (!ScrnIsRowInMargins(screen, screen->cur_row) \|\| !ScrnIsColInMargins(screen, screen->cur_col)) return; ... set_cur_col(screen, ScrnLeftMargin(xw)); if (amount > (i = screen->bot_marg - screen->cur_row + 1)) amount = i;'<br>xterm util.c, DeleteLine(), full-line delete (line 1785): 'ResetWrap(screen); if (!scroll_full_line) { scrollInMargins(xw, amount, screen->cur_row); } else { if (canSave && scroll_all_lines) {' |
| `dl_outside_the_region_does_nothing` | screen ["a", "b", "c", "d"]; cursor [3, 2] | 2 | VT510 RM, DL (https://vt100.net/docs/vt510-rm/DL.html): "DL has no effect outside the scrolling margins."<br>xterm util.c, DeleteLine() (line 1759): 'if (!ScrnIsRowInMargins(screen, screen->cur_row) \|\| !ScrnIsColInMargins(screen, screen->cur_col)) return; ... set_cur_col(screen, ScrnLeftMargin(xw)); if (amount > (i = screen->bot_marg - screen->cur_row + 1)) amount = i;' |
| `rep_repeats_the_last_printed_char` | screen ["aaaa"]; cursor [0, 4] | 1 | xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps b Repeat the preceding graphic character Ps times (REP)."<br>ECMA-48 5th edition (June 1991), 8.3.103 REP (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "REP is used to indicate that the preceding character in the data stream, if it is a graphic character (represented by one or more bit combinations) including SPACE, is to be repeated n times, where n equals the value of Pn. If the character preceding REP is a control function or part of a control function, the effect of REP is not defined by this Standard."<br>xterm charproc.c, case CASE_REP (line 6214): 'if (CharWidth(screen, sp->lastchar) > 0) { ... repeated[0] = (IChar) sp->lastchar; while (count-- > 0) { dotext(xw, screen->gsets[(int) (screen->curgl)], repeated, 1); }' |
| `rep_after_a_control_does_nothing` | screen ["Xaa"]; cursor [0, 1] | 1 | xterm charproc.c, doparsing(), end of the parse (line 6577): 'if (sp->parsestate == sp->groundtable) sp->lastchar = thischar; ... int thischar = -1;'<br>xterm charproc.c, case CASE_REP (line 6214): 'if (CharWidth(screen, sp->lastchar) > 0) { ... repeated[0] = (IChar) sp->lastchar; while (count-- > 0) { dotext(xw, screen->gsets[(int) (screen->curgl)], repeated, 1); }'<br>ECMA-48 5th edition (June 1991), 8.3.103 REP (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "REP is used to indicate that the preceding character in the data stream, if it is a graphic character (represented by one or more bit combinations) including SPACE, is to be repeated n times, where n equals the value of Pn. If the character preceding REP is a control function or part of a control function, the effect of REP is not defined by this Standard." |
| `rep_after_a_sequence_does_nothing` | screen ["abb"]; cursor [0, 3] | 1 | xterm charproc.c, doparsing(), end of the parse (line 6577): 'if (sp->parsestate == sp->groundtable) sp->lastchar = thischar; ... int thischar = -1;'<br>ECMA-48 5th edition (June 1991), 8.3.103 REP (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "REP is used to indicate that the preceding character in the data stream, if it is a graphic character (represented by one or more bit combinations) including SPACE, is to be repeated n times, where n equals the value of Pn. If the character preceding REP is a control function or part of a control function, the effect of REP is not defined by this Standard." |
| `rep_twice_repeats_once` | screen ["aaa"]; cursor [0, 3] | 1 | xterm charproc.c, doparsing(), end of the parse (line 6577): 'if (sp->parsestate == sp->groundtable) sp->lastchar = thischar; ... int thischar = -1;'<br>xterm charproc.c, doparsing(), printable text (line 3419): 'sp->print_area[sp->print_used++] = (IChar) c; sp->lastchar = thischar = (int) c;' |
| `rep_repeats_a_wide_char` | screen ["中中中"]; cursor [0, 6] | 1 | xterm charproc.c, case CASE_REP (line 6214): 'if (CharWidth(screen, sp->lastchar) > 0) { ... repeated[0] = (IChar) sp->lastchar; while (count-- > 0) { dotext(xw, screen->gsets[(int) (screen->curgl)], repeated, 1); }' |
| `rep_wraps_like_printing` | screen ["aaaaa", "aa"]; cursor [1, 2]; wrapped [0] | 1 | xterm charproc.c, case CASE_REP (line 6214): 'if (CharWidth(screen, sp->lastchar) > 0) { ... repeated[0] = (IChar) sp->lastchar; while (count-- > 0) { dotext(xw, screen->gsets[(int) (screen->curgl)], repeated, 1); }'<br>xterm charproc.c, dotext() (line 7291): 'if (screen->do_wrap) { screen->do_wrap = False; if ((xw->flags & WRAPAROUND)) { WrapLine(xw); }' |
| `irm_inserts_before_printing` | screen ["XYabcd"]; cursor [0, 2] | 2 | VT510 RM, IRM (https://vt100.net/docs/vt510-rm/IRM.html): "If IRM mode is set, then new characters move characters in page memory to the right. Characters moved past the page's right border are lost. If IRM mode is reset, then new characters replace the character at the cursor position."<br>xterm charproc.c, ansi_modes() case 4 (line 7503): 'case 4: /* IRM */ (*func) (&xw->flags, INSERT);'<br>xterm util.c, WriteText() (line 1554): 'if we are in insert-mode, reserve space for the new cells ... if (attr_flags & INSERT) { InsertChar(xw, cells); }' |
| `irm_drops_characters_past_the_edge` | screen ["Xabcd"]; cursor [0, 1] | 2 | VT510 RM, IRM (https://vt100.net/docs/vt510-rm/IRM.html): "If IRM mode is set, then new characters move characters in page memory to the right. Characters moved past the page's right border are lost. If IRM mode is reset, then new characters replace the character at the cursor position."<br>xterm util.c, WriteText() (line 1554): 'if we are in insert-mode, reserve space for the new cells ... if (attr_flags & INSERT) { InsertChar(xw, cells); }'<br>xterm util.c, InsertChar() (line 1889): 'Insert 'amount' blanks at the cursor's position, no wraparound ... ResetWrap(screen); limit = (unsigned) (right + 1 - screen->cur_col); if (amount > limit) amount = limit;' |
| `irm_repairs_a_wide_char_pushed_off` | screen ["Xabc"]; cursor [0, 1]; cells [{"row": 0, "col": 4, "kind": "narrow"}] | 1 | xterm util.c, WriteText() (line 1554): 'if we are in insert-mode, reserve space for the new cells ... if (attr_flags & INSERT) { InsertChar(xw, cells); }'<br>xterm util.c, InsertChar(), wide characters (line 1941): 'If we shift part of a multi-column character, fill the rest of it with blanks. Do similar repair for the text which will be shifted into the right-margin.'<br>xterm util.c, DamagedCells() (line 171): 'We will modify the 'n' cells beginning at the current position. Some of those cells may be part of multi-column characters, including carryover from the left. Find the limits of the multi-column characters that we should fill with blanks, return true if filling is needed.' |
| `irm_reset_replaces_again` | screen ["XYbc"]; cursor [0, 2] | 2 | VT510 RM, IRM (https://vt100.net/docs/vt510-rm/IRM.html): "If IRM mode is set, then new characters move characters in page memory to the right. Characters moved past the page's right border are lost. If IRM mode is reset, then new characters replace the character at the cursor position."<br>xterm charproc.c, ansi_modes() case 4 (line 7503): 'case 4: /* IRM */ (*func) (&xw->flags, INSERT);' |
| `irm_damages_only_the_written_row` | damage {"rows": [1], "full": false, "cursor_or_modes": true} | 4 | jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "rows changed since the last take, plus "cursor or modes changed", so the host never adds the cursor row by hand (workaround 5)."<br>jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Damage tracking: "Report cursor and mode changes too (workaround 5)." |
| `scosc_scorc_save_and_restore` | screen ["", "  Y", "    X"]; cursor [1, 3]; cells [{"row": 1, "col": 2, "attrs": ["bold"]}, {"row": 2, "col": 4, "attrs": []}] | 2 | VT510 RM, SCOSC (https://vt100.net/docs/vt510-rm/SCOSC.html): "This command acts the same as the DECSC command, except that the page number where the cursor is located is not saved as a result of executing the command."<br>VT510 RM, SCORC (https://vt100.net/docs/vt510-rm/SCORC.html): "This command acts the same as the DECRC command, except that the cursor stays at the same page instead of moving to a page where the cursor was saved."<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI s Save cursor, available only when DECLRMM is disabled (SCOSC, also ANSI.SYS)."<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI u Restore cursor (SCORC, also ANSI.SYS)."<br>xterm charproc.c, case CASE_ANSI_SC (line 4950): '} else if (only_default()) { TRACE(("CASE_ANSI_SC - save cursor\n")); CursorSave(xw);' |
| `csi_s_with_a_parameter_does_not_save` | screen ["Xb", "", ""]; cursor [0, 1] | 1 | xterm charproc.c, case CASE_ANSI_SC (line 4950): '} else if (only_default()) { TRACE(("CASE_ANSI_SC - save cursor\n")); CursorSave(xw);'<br>xterm charproc.c, case CASE_ANSI_RC (line 4963): 'case CASE_ANSI_RC: if (!only_default()) break; /* FALLTHRU */ case CASE_DECRC: ... CursorRestore(xw);'<br>VT510 RM, DECRC (https://vt100.net/docs/vt510-rm/DECRC.html): "If nothing was saved by DECSC, then DECRC performs the following actions: Moves the cursor to the home position (upper left of screen). Resets origin mode (DECOM). Turns all character attributes off (normal setting). Maps the ASCII character set into GL, and the DEC Supplemental Graphic set into GR." |
| `csi_u_restores_the_decsc_slot` | screen ["", "  X", ""]; cursor [1, 3] | 1 | xterm charproc.c, case CASE_ANSI_RC (line 4963): 'case CASE_ANSI_RC: if (!only_default()) break; /* FALLTHRU */ case CASE_DECRC: ... CursorRestore(xw);'<br>VT510 RM, SCORC (https://vt100.net/docs/vt510-rm/SCORC.html): "This command acts the same as the DECRC command, except that the cursor stays at the same page instead of moving to a page where the cursor was saved." |

### 02-erase.toml

| Case | Expected | P | Source quotes |
|---|---|---|---|
| `ed0_erases_from_the_cursor_down` | screen ["aaaaa", "bb", ""]; cursor [1, 2] | 2 | VT510 RM, ED (https://vt100.net/docs/vt510-rm/ED.html): "Ps Area Erased 0 (default) From the cursor through the end of the display 1 From the beginning of the display through the cursor 2 The complete display"<br>xterm util.c, ClearBelow() (line 2124): 'Clear from cursor position to end of display, inclusive. ... ClearRight(xw, -1);' |
| `ed0_blanks_take_only_the_background` | screen ["", ""]; cells [{"row": 0, "col": 0, "attrs": [], "bg": "1"}, {"row": 1, "col": 4, "attrs": [], "bg": "1"}] | 1 | xterm terminfo source (xterm-basic, which xterm-256color reaches through xterm-new and xterm+nofkeys, line 1202): 'bce,'<br>xterm util.c, ClearCurBackground() (line 5947): 'Using the "current" SGR background, clear a rectangle.'<br>xterm screen.c, ClearCells() (line 863): 'flags = (int) ((unsigned) flags \| TERM_COLOR_FLAGS(xw)); ... CellColor p = xtermColorPair(xw);'<br>xterm util.c, ClearBelow() (line 2124): 'Clear from cursor position to end of display, inclusive. ... ClearRight(xw, -1);' |
| `ed0_clears_pending_wrap` | screen ["abcdX", ""]; cursor [0, 4] | 1 | xterm util.c, ClearBelow() (line 2124): 'Clear from cursor position to end of display, inclusive. ... ClearRight(xw, -1);'<br>xterm util.c, ClearRight(), wrap flag (line 2316): 'with the right part cleared, we can't be wrapping ... LineClrWrapped(ld); ShowWrapMarks(xw, screen->cur_row, ld); ResetWrap(screen);' |
| `el0_erases_to_the_end_of_the_line` | screen ["abc"]; cursor [0, 3] | 2 | VT510 RM, EL (https://vt100.net/docs/vt510-rm/EL.html): "Ps Section Erased 0 (default) From the cursor through the end of the line 1 From the beginning of the line through the cursor 2 The complete line"<br>xterm util.c, ClearRight() (line 2272): 'Clear the next n characters on the cursor's line, including the cursor's position. ... if (len > (unsigned) n) len = (unsigned) n; ... with the right part cleared, we can't be wrapping' |
| `el0_with_pending_wrap_erases_the_last_column` | screen ["abcd", ""]; cursor [0, 4]; pending_wrap false | 1 | xterm util.c, ClearRight() (line 2272): 'Clear the next n characters on the cursor's line, including the cursor's position. ... if (len > (unsigned) n) len = (unsigned) n; ... with the right part cleared, we can't be wrapping'<br>xterm util.c, ClearRight(), wrap flag (line 2316): 'with the right part cleared, we can't be wrapping ... LineClrWrapped(ld); ShowWrapMarks(xw, screen->cur_row, ld); ResetWrap(screen);' |
| `el1_erases_through_the_cursor` | screen ["    efgh"]; cursor [0, 3] | 2 | VT510 RM, EL (https://vt100.net/docs/vt510-rm/EL.html): "Ps Section Erased 0 (default) From the cursor through the end of the line 1 From the beginning of the line through the cursor 2 The complete line"<br>xterm util.c, ClearLeft() (line 2323): 'Clear first part of cursor's line, inclusive. ... unsigned len = (unsigned) screen->cur_col + 1;' |
| `el2_erases_the_line` | screen ["", "def"]; cursor [0, 1] | 2 | VT510 RM, EL (https://vt100.net/docs/vt510-rm/EL.html): "Ps Section Erased 0 (default) From the cursor through the end of the line 1 From the beginning of the line through the cursor 2 The complete line"<br>xterm util.c, ClearLine() (line 2348): 'Erase the cursor's line. ... unsigned len = (unsigned) MaxCols(screen);' |
| `el0_repairs_a_split_wide_char` | screen ["a"]; cursor [0, 2]; cells [{"row": 0, "col": 1, "kind": "narrow"}] | 1 | xterm util.c, ClearRight(), wide characters (line 2298): 'if (DamagedCurCells(screen, len, &kl, &kr) && kr >= kl) {'<br>xterm util.c, DamagedCells() (line 171): 'We will modify the 'n' cells beginning at the current position. Some of those cells may be part of multi-column characters, including carryover from the left. Find the limits of the multi-column characters that we should fill with blanks, return true if filling is needed.' |
| `ech_erases_without_moving` | screen ["ab   fgh"]; cursor [0, 2] | 2 | VT510 RM, ECH (https://vt100.net/docs/vt510-rm/ECH.html): "ECH clears character attributes from erased character positions. ECH works inside or outside the scrolling margins."<br>xterm charproc.c, case CASE_ECH (line 4059): 'do_erase_char(xw, one_if_default(0), OFF_PROTECT);'<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps X Erase Ps Character(s) (default = 1) (ECH)." |
| `ech_repairs_a_wide_char_at_its_end` | screen ["a   cd"]; cursor [0, 1]; cells [{"row": 0, "col": 3, "kind": "narrow"}] | 1 | xterm util.c, ClearRight(), wide characters (line 2298): 'if (DamagedCurCells(screen, len, &kl, &kr) && kr >= kl) {'<br>xterm util.c, DamagedCells() (line 171): 'We will modify the 'n' cells beginning at the current position. Some of those cells may be part of multi-column characters, including carryover from the left. Find the limits of the multi-column characters that we should fill with blanks, return true if filling is needed.' |
| `ech_stops_at_the_end_of_the_line` | screen ["ab", "fg"]; cursor [0, 2] | 2 | xterm charproc.c, case CASE_ECH (line 4059): 'do_erase_char(xw, one_if_default(0), OFF_PROTECT);'<br>xterm util.c, ClearRight() (line 2272): 'Clear the next n characters on the cursor's line, including the cursor's position. ... if (len > (unsigned) n) len = (unsigned) n; ... with the right part cleared, we can't be wrapping' |
| `lf_scroll_fills_with_the_background` | screen ["", ""]; scrollback ["a"]; cells [{"row": 0, "col": 0, "bg": "default"}, {"row": 1, "col": 0, "bg": "4"}] | 1 | xterm terminfo source (xterm-basic, which xterm-256color reaches through xterm-new and xterm+nofkeys, line 1202): 'bce,'<br>xterm util.c, ClearCurBackground() (line 5947): 'Using the "current" SGR background, clear a rectangle.'<br>xterm screen.c, ScrnClearLines() (line 1089): 'ScrnClearLines(XtermWidget xw, ScrnBuf sb, int where, unsigned n, unsigned size) ... memset(work->charData, 0, clearSize * sizeof(CharData)); if (TERM_COLOR_FLAGS(xw)) { FillIAttr(work->attribs, flags, (size_t) clearSize); ... CellColor p = xtermColorPair(xw);' |

### 02-esc.toml

| Case | Expected | P | Source quotes |
|---|---|---|---|
| `decsc_decrc_restore_position_and_sgr` | screen ["", "  Y", "    X"]; cursor [1, 3]; cells [{"row": 1, "col": 2, "text": "Y", "attrs": ["bold"]}, {"row": 2, "col": 4, "text": "X", "attrs": []}] | 2 | VT510 RM, DECSC (https://vt100.net/docs/vt510-rm/DECSC.html): "Saves the following items in the terminal's memory: Cursor position Character attributes set by the SGR command Character sets (G0, G1, G2, or G3) currently in GL and GR Wrap flag (autowrap or no autowrap) State of origin mode (DECOM)"<br>VT510 RM, DECRC (https://vt100.net/docs/vt510-rm/DECRC.html): "Restores the terminal to the state saved by the save cursor (DECSC) function."<br>xterm cursor.c, CursorSave2() (line 422): 'sc->row = screen->cur_row; sc->col = screen->cur_col; sc->flags = xw->flags; sc->curgl = screen->curgl; sc->curgr = screen->curgr; sc->wrap_flag = screen->do_wrap; ... saveCharsets(screen, sc->gsets);'<br>xterm cursor.c, CursorRestoreFlags() (line 493): 'if (sc->saved) { restoreCharsets(screen, sc->gsets); screen->curgl = sc->curgl; screen->curgr = sc->curgr; } else { resetCharsets(screen); } ... UIntClr(xw->flags, our_flags); UIntSet(xw->flags, sc->flags & our_flags);'<br>xterm charproc.c, case CASE_DECSC (line 4958): 'TRACE(("CASE_DECSC - save cursor\n")); CursorSave(xw);' |
| `decsc_saves_origin_mode` | screen ["", "X", "", "", ""]; cursor [1, 1] | 2 | VT510 RM, DECSC (https://vt100.net/docs/vt510-rm/DECSC.html): "Saves the following items in the terminal's memory: Cursor position Character attributes set by the SGR command Character sets (G0, G1, G2, or G3) currently in GL and GR Wrap flag (autowrap or no autowrap) State of origin mode (DECOM)"<br>xterm cursor.c, DECSC_FLAGS (line 480): '#define DECSC_FLAGS (ATTRIBUTES\|ORIGIN\|PROTECTED)'<br>xterm cursor.c, CursorRestoreFlags(), origin mode (line 503): 'if ((xw->flags & ORIGIN)) { CursorSet(screen, sc->row - screen->top_marg,'<br>xterm cursor.c, CursorSet(), origin mode (line 86): 'if (flags & ORIGIN) { use_row += screen->top_marg; max_row = screen->bot_marg; }' |
| `decsc_saves_pending_wrap` | screen ["Ybcde", "X"]; cursor [1, 1]; wrapped [0] | 1 | VT510 RM, DECSC (https://vt100.net/docs/vt510-rm/DECSC.html): "Saves the following items in the terminal's memory: Cursor position Character attributes set by the SGR command Character sets (G0, G1, G2, or G3) currently in GL and GR Wrap flag (autowrap or no autowrap) State of origin mode (DECOM)"<br>xterm cursor.c, CursorSave2() (line 422): 'sc->row = screen->cur_row; sc->col = screen->cur_col; sc->flags = xw->flags; sc->curgl = screen->curgl; sc->curgr = screen->curgr; sc->wrap_flag = screen->do_wrap; ... saveCharsets(screen, sc->gsets);'<br>xterm cursor.c, CursorRestoreFlags(), wrap (line 513): 'screen->do_wrap = sc->wrap_flag; /* after CursorSet/ResetWrap */'<br>xterm cursor.c, the DECSC comment block (line 445): 'We save/restore all visible attributes, plus wrapping, origin mode, and the selective erase attribute. ... The LCF is saved/restored by the Save/Restore Cursor (DECSC/DECRC) control sequences.' |
| `decsc_saves_charsets` | screen ["─"]; cursor [0, 1] | 2 | VT510 RM, DECSC (https://vt100.net/docs/vt510-rm/DECSC.html): "Saves the following items in the terminal's memory: Cursor position Character attributes set by the SGR command Character sets (G0, G1, G2, or G3) currently in GL and GR Wrap flag (autowrap or no autowrap) State of origin mode (DECOM)"<br>xterm cursor.c, CursorSave2() (line 422): 'sc->row = screen->cur_row; sc->col = screen->cur_col; sc->flags = xw->flags; sc->curgl = screen->curgl; sc->curgr = screen->curgr; sc->wrap_flag = screen->do_wrap; ... saveCharsets(screen, sc->gsets);'<br>xterm cursor.c, CursorRestoreFlags() (line 493): 'if (sc->saved) { restoreCharsets(screen, sc->gsets); screen->curgl = sc->curgl; screen->curgr = sc->curgr; } else { resetCharsets(screen); } ... UIntClr(xw->flags, our_flags); UIntSet(xw->flags, sc->flags & our_flags);' |
| `decsc_saves_gl` | screen ["─"]; cursor [0, 1] | 2 | VT510 RM, DECSC (https://vt100.net/docs/vt510-rm/DECSC.html): "Saves the following items in the terminal's memory: Cursor position Character attributes set by the SGR command Character sets (G0, G1, G2, or G3) currently in GL and GR Wrap flag (autowrap or no autowrap) State of origin mode (DECOM)"<br>xterm cursor.c, CursorSave2() (line 422): 'sc->row = screen->cur_row; sc->col = screen->cur_col; sc->flags = xw->flags; sc->curgl = screen->curgl; sc->curgr = screen->curgr; sc->wrap_flag = screen->do_wrap; ... saveCharsets(screen, sc->gsets);'<br>xterm cursor.c, CursorRestoreFlags() (line 493): 'if (sc->saved) { restoreCharsets(screen, sc->gsets); screen->curgl = sc->curgl; screen->curgr = sc->curgr; } else { resetCharsets(screen); } ... UIntClr(xw->flags, our_flags); UIntSet(xw->flags, sc->flags & our_flags);'<br>xterm charproc.c, case CASE_SO (line 3832): 'case CASE_SO: screen->curgl = 1;' |
| `decrc_without_save_homes_and_resets` | screen ["qX", "", ""]; cursor [0, 2]; cells [{"row": 0, "col": 0, "text": "q", "attrs": []}] | 2 | VT510 RM, DECRC (https://vt100.net/docs/vt510-rm/DECRC.html): "If nothing was saved by DECSC, then DECRC performs the following actions: Moves the cursor to the home position (upper left of screen). Resets origin mode (DECOM). Turns all character attributes off (normal setting). Maps the ASCII character set into GL, and the DEC Supplemental Graphic set into GR."<br>xterm cursor.c, CursorRestoreFlags() (line 493): 'if (sc->saved) { restoreCharsets(screen, sc->gsets); screen->curgl = sc->curgl; screen->curgr = sc->curgr; } else { resetCharsets(screen); } ... UIntClr(xw->flags, our_flags); UIntSet(xw->flags, sc->flags & our_flags);' |
| `decaln_fills_resets_margins_and_homes` | screen ["EEE", "EEE", "Y"]; cursor [2, 1]; scrollback ["XEE"]; cells [{"row": 2, "col": 0, "text": "Y", "attrs": []}] | 2 | VT510 RM, DECALN (https://vt100.net/docs/vt510-rm/DECALN.html): "This control function fills the complete screen area with a test pattern used for adjusting screen alignment."<br>VT510 RM, DECALN (https://vt100.net/docs/vt510-rm/DECALN.html): "DECALN sets the margins to the extremes of the page, and moves the cursor to the home position."<br>xterm charproc.c, case CASE_DECALN (line 4897): 'UIntClr(xw->flags, ORIGIN); screen->do_wrap = False; resetRendition(xw); resetMargins(xw); xterm_ResetDouble(xw); CursorSet(screen, 0, 0, xw->flags); ... ScrnFillRectangle(xw, &myRect, 'E', nrc_ASCII, 0, False);' |
| `ind_scrolls_at_the_bottom_margin` | screen ["", " b", ""]; cursor [1, 2]; scrollback [] | 3 | VT510 RM, IND (https://vt100.net/docs/vt510-rm/IND.html): "IND moves the cursor down one line in the same column. If the cursor is at the bottom margin, then the screen performs a scroll-up."<br>xterm charproc.c, case CASE_IND (line 5484): 'TRACE(("CASE_IND - index\n")); xtermIndex(xw, 1);'<br>xterm cursor.c, xtermIndex() (line 297): 'indexing when below scrolling region is cursor down. ... if (screen->cur_row > screen->bot_marg \|\| screen->cur_row + amount <= screen->bot_marg ... CursorDown(screen, j = screen->bot_marg - screen->cur_row); xtermScroll(xw, amount - j);'<br>xterm util.c, xtermScroll() (line 968): 'limit = screen->bot_marg - screen->top_marg + 1; if (amount > limit) amount = limit; if (amount <= 0) return; ... Boolean scroll_all_lines = (Boolean) (screen->scrollWidget && !screen->whichBuf && screen->top_marg == 0);'<br>jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 9: "9. **A scroll region pushes lines into scrollback only when it covers the whole screen.** Both engines push whenever the top margin is row 0, which leaves the rows below a bottom margin with the wrong line numbers (#41)." |
| `nel_returns_and_scrolls` | screen ["c", "d"]; cursor [1, 1]; scrollback ["ab"] | 2 | VT510 RM, NEL (https://vt100.net/docs/vt510-rm/NEL.html): "Moves cursor to first position on next line. If cursor is at bottom margin, then screen performs a scroll-up."<br>xterm charproc.c, case CASE_NEL (line 5504): 'xtermIndex(xw, 1); CarriageReturn(xw);'<br>xterm cursor.c, xtermIndex() (line 297): 'indexing when below scrolling region is cursor down. ... if (screen->cur_row > screen->bot_marg \|\| screen->cur_row + amount <= screen->bot_marg ... CursorDown(screen, j = screen->bot_marg - screen->cur_row); xtermScroll(xw, amount - j);' |
| `ri_scrolls_down_at_the_top_margin` | screen ["c", "a", "b"]; cursor [0, 1]; scrollback [] | 2 | VT100 User Guide, chapter 3, RI (https://vt100.net/docs/vt100-ug/chapter3.html): "RI – Reverse Index ESC M Move the active position to the same horizontal position on the preceding line. If the active position is at the top margin, a scroll down is performed."<br>xterm charproc.c, case CASE_RI (line 5529): 'TRACE(("CASE_RI - reverse index\n")); RevIndex(xw, 1);'<br>xterm cursor.c, RevIndex() (line 324): 'reverse indexing when above scrolling region is cursor up. ... if (screen->cur_row < screen->top_marg \|\| screen->cur_row - amount >= screen->top_marg ... RevScroll(xw, amount - (screen->cur_row - screen->top_marg)); CursorUp(screen, screen->cur_row - screen->top_marg);' |
| `ri_in_a_region` | screen ["a", "X", "b", "d"]; cursor [1, 1] | 2 | VT100 User Guide, chapter 3, RI (https://vt100.net/docs/vt100-ug/chapter3.html): "RI – Reverse Index ESC M Move the active position to the same horizontal position on the preceding line. If the active position is at the top margin, a scroll down is performed."<br>xterm cursor.c, RevIndex() (line 324): 'reverse indexing when above scrolling region is cursor up. ... if (screen->cur_row < screen->top_marg \|\| screen->cur_row - amount >= screen->top_marg ... RevScroll(xw, amount - (screen->cur_row - screen->top_marg)); CursorUp(screen, screen->cur_row - screen->top_marg);'<br>xterm util.c, RevScroll() (line 1267): 'TRACE(("RevScroll count=%d\n", amount)); ... limit = screen->bot_marg - screen->top_marg + 1; if (amount > limit) amount = limit; if (amount <= 0) return;' |
| `hts_sets_a_stop` | screen ["    X"]; cursor [0, 5] | 2 | VT510 RM, HTS (https://vt100.net/docs/vt510-rm/HTS.html): "HTS sets a horizontal tab stop at the column position indicated by the value of the active column when the terminal receives an HTS."<br>VT510 RM, TBC (https://vt100.net/docs/vt510-rm/TBC.html): "0 or none (default) The terminal only clears the tab stop at the cursor. 3 The terminal clears all tab stops."<br>xterm charproc.c, case CASE_HTS (line 5511): 'TabSet(xw->tabs, screen->cur_col);'<br>xterm tabs.c, TabNext() (line 104): 'returns the column of the next tabstop (or MAX_TABS - 1 if there are no more). ... A tabstop at col is ignored. ... return (MAX_TABS - 1);' |
| `deckpam_sets_application_keypad` | modes {"set": ["keypad"]} | 2 | VT510 RM, DECKPAM (https://vt100.net/docs/vt510-rm/DECKPAM.html): "DECKPAM enables the numeric keypad to send application sequences to the host."<br>xterm charproc.c, case CASE_DECKPAM (line 4978): 'TRACE(("CASE_DECKPAM\n")); xw->keyboard.flags \|= MODE_DECKPAM;'<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "ESC = Application Keypad (DECKPAM). ESC > Normal Keypad (DECKPNM), VT100." |
| `deckpnm_resets_numeric_keypad` | modes {"reset": ["keypad"]} | 2 | VT510 RM, DECKPNM (https://vt100.net/docs/vt510-rm/DECKPNM.html): "DECKPNM enables the keypad to send numeric characters to the host."<br>xterm charproc.c, case CASE_DECKPNM (line 4986): 'UIntClr(xw->keyboard.flags, MODE_DECKPAM);'<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "ESC = Application Keypad (DECKPAM). ESC > Normal Keypad (DECKPNM), VT100." |
| `st_outside_a_string_is_a_no_op` | screen ["ab"]; cursor [0, 2]; output [] | 2 | ECMA-48 5th edition (June 1991), 8.3.143 ST (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "ST is used as the closing delimiter of a control string opened by APPLICATION PROGRAM COMMAND (APC), DEVICE CONTROL STRING (DCS), OPERATING SYSTEM COMMAND (OSC), PRIVACY MESSAGE (PM), or START OF STRING (SOS)."<br>xterm charproc.c, case CASE_ST (line 5343): 'if (!sp->string_used && !sp->string_args) { ResetState(sp); break; }'<br>Paul Williams, DEC ANSI parser (https://vt100.net/emu/dec_ansi_parser), escape state: "receiving the ESC character will “cancel” the control string, so the ST control function that is invoked by the arrival of the following “\” is essentially a “no-op” function." |
| `dec_graphics_into_g0` | screen ["┌─┐│q"]; cursor [0, 5] | 2 | VT100 User Guide, chapter 3, Table 3-9 (https://vt100.net/docs/vt100-ug/chapter3.html): "154 l Upper-left corner"<br>VT100 User Guide, chapter 3, Table 3-9 (https://vt100.net/docs/vt100-ug/chapter3.html): "161 q Horizontal line - Scan 5"<br>VT100 User Guide, chapter 3, Table 3-9 (https://vt100.net/docs/vt100-ug/chapter3.html): "153 k Upper-right corner"<br>VT100 User Guide, chapter 3, Table 3-9 (https://vt100.net/docs/vt100-ug/chapter3.html): "170 x \| Vertical bar"<br>VT510 RM, SCS (https://vt100.net/docs/vt510-rm/SCS.html): "0 DEC Special Graphic"<br>xterm charsets.c, nrc_DEC_Spec_Graphic (line 426): 'case nrc_DEC_Spec_Graphic: if (seven > 0x5f && seven <= 0x7e) { ... chr = (int) dec2ucs(screen, (unsigned) (seven - 0x5f)); ... } else if (chr == 0x5f) { chr = 0;'<br>xterm fontutils.c, dec2ucs() (line 4927): 'dec2ucs(TScreen *screen, unsigned ch) ... MY_UCS(0x250c, 13); /* box drawings light down and right */ ... MY_UCS(0x2500, 18); /* box drawings light horizontal */'<br>xterm fontutils.c, dec2ucs() (line 4927): 'dec2ucs(TScreen *screen, unsigned ch) ... MY_UCS(0x2510, 12); /* box drawings light down and left */ ... MY_UCS(0x2502, 25); /* box drawings light vertical */' |
| `dec_graphics_into_g1_with_so_si` | screen ["qq─q"]; cursor [0, 4] | 2 | VT510 RM, SCS (https://vt100.net/docs/vt510-rm/SCS.html): "I 94-Character G-set ( G0 ) G1 * G2 + G3"<br>VT100 User Guide, chapter 3, Table 3-10 (https://vt100.net/docs/vt100-ug/chapter3.html): "SO 016 Invoke G1 character set, as designated by SCS control sequence. SI 017 Select G0 character set, as selected by ESC ( sequence."<br>xterm charproc.c, case CASE_SO (line 3832): 'case CASE_SO: screen->curgl = 1;'<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "ESC ) C Designate G1 Character Set, ISO 2022, VT100. The same character sets apply as for ESC ( C . ESC * C Designate G2 Character Set, ISO 2022, VT220. The same character sets apply as for ESC ( C . ESC + C Designate G3 Character Set, ISO 2022, VT220."<br>xterm fontutils.c, dec2ucs() (line 4927): 'dec2ucs(TScreen *screen, unsigned ch) ... MY_UCS(0x250c, 13); /* box drawings light down and right */ ... MY_UCS(0x2500, 18); /* box drawings light horizontal */' |
| `ascii_into_g1` | screen ["─q"]; cursor [0, 2] | 2 | VT510 RM, SCS (https://vt100.net/docs/vt510-rm/SCS.html): "I 94-Character G-set ( G0 ) G1 * G2 + G3"<br>VT100 User Guide, chapter 3, Table 3-10 (https://vt100.net/docs/vt100-ug/chapter3.html): "SO 016 Invoke G1 character set, as designated by SCS control sequence. SI 017 Select G0 character set, as selected by ESC ( sequence."<br>xterm charproc.c, case CASE_SO (line 3832): 'case CASE_SO: screen->curgl = 1;'<br>VT100 User Guide, chapter 3, Table 3-9 (https://vt100.net/docs/vt100-ug/chapter3.html): "161 q Horizontal line - Scan 5" |
| `s7c1t_is_accepted` | screen ["ab"]; output [] | 2 | xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "ESC SP F 7-bit controls (S7C1T), VT220."<br>xterm charproc.c, case CASE_S7C1T (line 6183): 'if (screen->vtXX_level >= 2) { show_8bit_control(False); ResetState(sp); }' |
| `introducers_start_their_sequences` | screen ["AB"]; cursor [0, 2]; output []; cells [{"row": 0, "col": 0, "attrs": ["bold"]}, {"row": 0, "col": 1, "attrs": []}] | 2 | ECMA-48 5th edition (June 1991), 8.3.16 CSI (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "CSI is used as the first character of a control sequence, see 5.4."<br>ECMA-48 5th edition (June 1991), 8.3.89 OSC (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "OSC is used as the opening delimiter of a control string for operating system use."<br>ECMA-48 5th edition (June 1991), 8.3.27 DCS (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "DCS is used as the opening delimiter of a control string for device control use."<br>ECMA-48 5th edition (June 1991), 8.3.2 APC (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "APC is used as the opening delimiter of a control string for application program use."<br>ECMA-48 5th edition (June 1991), 8.3.94 PM (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "PM is used as the opening delimiter of a control string for privacy message use."<br>ECMA-48 5th edition (June 1991), 8.3.128 SOS (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "SOS is used as the opening delimiter of a control string."<br>Paul Williams, DEC ANSI parser (https://vt100.net/emu/dec_ansi_parser), escape state: "This will immediately cancel any escape sequence, control sequence or control string in progress." |
| `esc_esc_restarts_the_escape` | screen ["A"]; cells [{"row": 0, "col": 0, "text": "A", "attrs": ["bold"]}] | 2 | Paul Williams, DEC ANSI parser (https://vt100.net/emu/dec_ansi_parser), escape state: "This will immediately cancel any escape sequence, control sequence or control string in progress."<br>Paul Williams, DEC ANSI parser (https://vt100.net/emu/dec_ansi_parser), escape state: "anywhere 1B escape entry / clear" |

### 02-modes.toml

| Case | Expected | P | Source quotes |
|---|---|---|---|
| `lnm_applies_to_vt_and_ff` | screen ["ab", "cd", "ef"]; cursor [2, 2] | 2 | VT510 RM, LNM (https://vt100.net/docs/vt510-rm/LNM.html): "If LNM is set, then the cursor moves to the first column on the next line when the terminal receives an LF, FF, or VT character."<br>xterm charproc.c, case CASE_VMOT (line 3795): 'xtermIndex(xw, 1); if (xw->flags & LINEFEED) CarriageReturn(xw);' |
| `lnm_reset_restores_plain_linefeed` | screen ["ab", "  cd", ""]; cursor [1, 4] | 2 | VT510 RM, LNM (https://vt100.net/docs/vt510-rm/LNM.html): "If LNM is reset, then the cursor moves to the current column on the next line when the terminal receives an LF, FF, or VT character."<br>xterm charproc.c, case CASE_VMOT (line 3795): 'xtermIndex(xw, 1); if (xw->flags & LINEFEED) CarriageReturn(xw);' |
| `sm_rm_set_and_reset_several_modes` | modes {"set": ["20"], "reset": ["4"]} | 2 | xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Pm h Set Mode (SM). Ps = 2 ⇒ Keyboard Action Mode (KAM). Ps = 4 ⇒ Insert Mode (IRM). Ps = 12 ⇒ Send/receive (SRM). Ps = 20 ⇒ Automatic Newline (LNM)."<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Pm l Reset Mode (RM). Ps = 2 ⇒ Keyboard Action Mode (KAM). Ps = 4 ⇒ Replace Mode (IRM)."<br>ECMA-48 5th edition (June 1991), 8.3.125 SM (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "SM causes the modes of the receiving device to be set as specified by the parameter values: 1 GUARDED AREA TRANSFER MODE (GATM) 2 KEYBOARD ACTION MODE (KAM) 3 CONTROL REPRESENTATION MODE (CRM) 4 INSERTION REPLACEMENT MODE (IRM)"<br>ECMA-48 5th edition (June 1991), 8.3.106 RM (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "RM causes the modes of the receiving device to be reset as specified by the parameter values: 1 GUARDED AREA TRANSFER MODE (GATM) 2 KEYBOARD ACTION MODE (KAM) 3 CONTROL REPRESENTATION MODE (CRM) 4 INSERTION REPLACEMENT MODE (IRM)" |
| `decset_decrst_several_modes` | modes {"set": ["?2004"], "reset": ["?6"]} | 2 | xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI ? Pm h DEC Private Mode Set (DECSET)."<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI ? Pm l DEC Private Mode Reset (DECRST)."<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 6 ⇒ Normal Cursor Mode (DECOM), VT100."<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 2004 ⇒ Set bracketed paste mode, xterm ." |

### 02-scroll.toml

| Case | Expected | P | Source quotes |
|---|---|---|---|
| `xthimouse_form_is_consumed` | screen ["a", "b", "c"]; cursor [2, 1] | 3 | xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps ; Ps ; Ps ; Ps ; Ps T Initiate highlight mouse tracking (XTHIMOUSE), xterm."<br>xterm charproc.c, case CASE_TRACK_MOUSE (line 4083): 'A single parameter other than zero is always scroll-down. ... if (nparam > 1 \|\| GetParam(0) == 0) {'<br>jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), row XTHIMOUSE: "\| `CSI Ps ; Ps ; Ps ; Ps ; Ps T` \| XTHIMOUSE \| P \| P \| obsolete \| won't \| Both scroll down by the first parameter instead; consume it. \|" |
| `su_scrolls_into_scrollback` | screen ["c", "", ""]; cursor [2, 1]; scrollback ["a", "b"] | 2 | xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps S Scroll up Ps lines (default = 1) (SU), VT420, ECMA-48."<br>xterm charproc.c, case CASE_SU (line 5435): 'xtermScroll(xw, one_if_default(0));'<br>jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), row `CSI Ps S`: "\| `CSI Ps S` \| SU scroll up \| Y \| Y \| yes \| v1 \| Lines go to scrollback per decision 9. \|"<br>jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 9: "9. **A scroll region pushes lines into scrollback only when it covers the whole screen.** Both engines push whenever the top margin is row 0, which leaves the rows below a bottom margin with the wrong line numbers (#41)." |
| `su_in_a_region_keeps_scrollback_empty` | screen ["a", "c", "", "d"]; cursor [0, 0]; scrollback [] | 2 | jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 9: "9. **A scroll region pushes lines into scrollback only when it covers the whole screen.** Both engines push whenever the top margin is row 0, which leaves the rows below a bottom margin with the wrong line numbers (#41)."<br>xterm util.c, xtermScroll() (line 968): 'limit = screen->bot_marg - screen->top_marg + 1; if (amount > limit) amount = limit; if (amount <= 0) return; ... Boolean scroll_all_lines = (Boolean) (screen->scrollWidget && !screen->whichBuf && screen->top_marg == 0);' |
| `su_clamps_its_count_to_the_region` | screen ["", "", ""]; cursor [2, 1]; scrollback ["a", "b", "c"] | 1 | xterm util.c, xtermScroll() (line 968): 'limit = screen->bot_marg - screen->top_marg + 1; if (amount > limit) amount = limit; if (amount <= 0) return; ... Boolean scroll_all_lines = (Boolean) (screen->scrollWidget && !screen->whichBuf && screen->top_marg == 0);'<br>xterm charproc.c, case CASE_SU (line 5435): 'xtermScroll(xw, one_if_default(0));' |
| `sd_scrolls_down` | screen ["", "a", "b"]; cursor [2, 1]; scrollback [] | 2 | xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps T Scroll down Ps lines (default = 1) (SD), VT420."<br>xterm charproc.c, case CASE_SD (line 4111): 'Cater to ECMA-48's typographical error... ... RevScroll(xw, one_if_default(0));'<br>xterm util.c, RevScroll() (line 1267): 'TRACE(("RevScroll count=%d\n", amount)); ... limit = screen->bot_marg - screen->top_marg + 1; if (amount > limit) amount = limit; if (amount <= 0) return;' |
| `sd_in_a_region` | screen ["a", "", "b", "d"]; cursor [0, 0] | 2 | xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps T Scroll down Ps lines (default = 1) (SD), VT420."<br>xterm util.c, RevScroll() (line 1267): 'TRACE(("RevScroll count=%d\n", amount)); ... limit = screen->bot_marg - screen->top_marg + 1; if (amount > limit) amount = limit; if (amount <= 0) return;' |
| `sd_blanks_take_the_background` | screen ["", "a"]; cursor [0, 1]; cells [{"row": 0, "col": 0, "bg": "1"}] | 1 | xterm terminfo source (xterm-basic, which xterm-256color reaches through xterm-new and xterm+nofkeys, line 1202): 'bce,'<br>xterm util.c, ClearCurBackground() (line 5947): 'Using the "current" SGR background, clear a rectangle.'<br>xterm screen.c, ScrnClearLines() (line 1089): 'ScrnClearLines(XtermWidget xw, ScrnBuf sb, int where, unsigned n, unsigned size) ... memset(work->charData, 0, clearSize * sizeof(CharData)); if (TERM_COLOR_FLAGS(xw)) { FillIAttr(work->attribs, flags, (size_t) clearSize); ... CellColor p = xtermColorPair(xw);' |

### 02-sgr.toml

| Case | Expected | P | Source quotes |
|---|---|---|---|
| `sgr0_resets_everything` | cells [{"row": 0, "col": 0, "attrs": ["bold", "italic", "underline", "inverse"], "fg": "1", "bg": "2"}, {"row": 0, "col": 1, "attrs": [], "fg": "default", "bg": "default"}, {"row": 0, "col": 2, "attrs": ["bold"]}, {"row": 0, "col": 3, "attrs": [], "fg": "default", "bg": "default"}] | 2 | ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "0 default rendition (implementation-defined), cancels the effect of any preceding occurrence of SGR in the data stream regardless of the setting of the GRAPHIC RENDITION COMBINATION MODE (GRCM)"<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 0 ⇒ Normal (default), VT100."<br>xterm charproc.c, case CASE_SGR (line 4405): 'case DEFAULT: /* FALLTHRU */ case 0: resetRendition(xw);' |
| `sgr_empty_parameter_is_zero` | cells [{"row": 0, "col": 0, "attrs": ["italic"]}] | 1 | ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "Parameter default value: Ps = 0"<br>xterm charproc.c, case CASE_SGR (line 4405): 'case DEFAULT: /* FALLTHRU */ case 0: resetRendition(xw);' |
| `sgr_bold_faint_italic` | cells [{"row": 0, "col": 0, "attrs": ["bold"]}, {"row": 0, "col": 1, "attrs": ["bold", "dim"]}, {"row": 0, "col": 2, "attrs": ["italic"]}] | 1 | ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "1 bold or increased intensity 2 faint, decreased intensity or second colour 3 italicized 4 singly underlined"<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 1 ⇒ Bold, VT100. Ps = 2 ⇒ Faint, decreased intensity, ECMA-48 2nd. Ps = 3 ⇒ Italicized, ECMA-48 2nd. Ps = 4 ⇒ Underlined, VT100."<br>xterm charproc.c, case CASE_SGR, SGR 2 and 3 (line 4420): 'case 2: /* faint, decreased intensity or second colour */ UIntSet(xw->flags, ATR_FAINT);'<br>xterm charproc.c, case CASE_SGR, SGR 22 (line 4468): 'case 22: /* reset 'bold' */ UIntClr(xw->flags, BOLD); ... UIntClr(xw->flags, ATR_FAINT);' |
| `sgr_underline_on_off_single` | cells [{"row": 0, "col": 0, "attrs": ["underline"]}, {"row": 0, "col": 1, "attrs": []}, {"row": 0, "col": 2, "attrs": ["underline"]}, {"row": 0, "col": 3, "attrs": []}] | 4 | kitty, Colored and styled underlines (https://sw.kovidgoyal.net/kitty/underlines/): "< ESC > [ 4 : 0 m # no underline < ESC > [ 4 : 1 m # straight underline < ESC > [ 4 : 2 m # double underline < ESC > [ 4 : 3 m # curly underline < ESC > [ 4 : 4 m # dotted underline < ESC > [ 4 : 5 m # dashed underline < ESC > [ 4 m # straight underline (for backwards compat) < ESC > [ 24 m # no underline (for backwards compat)" |
| `sgr_styled_underlines` | cells [{"row": 0, "col": 0, "attrs": ["double-underline"]}, {"row": 0, "col": 1, "attrs": ["undercurl"]}, {"row": 0, "col": 2, "attrs": ["dotted-underline"]}, {"row": 0, "col": 3, "attrs": ["dashed-underline"]}] | 4 | kitty, Colored and styled underlines (https://sw.kovidgoyal.net/kitty/underlines/): "< ESC > [ 4 : 0 m # no underline < ESC > [ 4 : 1 m # straight underline < ESC > [ 4 : 2 m # double underline < ESC > [ 4 : 3 m # curly underline < ESC > [ 4 : 4 m # dotted underline < ESC > [ 4 : 5 m # dashed underline < ESC > [ 4 m # straight underline (for backwards compat) < ESC > [ 24 m # no underline (for backwards compat)" |
| `sgr_blink` | cells [{"row": 0, "col": 0, "attrs": ["blink"]}, {"row": 0, "col": 1, "attrs": ["rapid-blink"]}, {"row": 0, "col": 2, "attrs": []}] | 3 | ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "5 slowly blinking (less then 150 per minute) 6 rapidly blinking (150 per minute or more)"<br>ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "22 normal colour or normal intensity (neither bold nor faint) 23 not italicized, not fraktur 24 not underlined (neither singly nor doubly) 25 steady (not blinking)"<br>xterm charproc.c, case CASE_SGR, SGR 5 and 6 (line 4440): 'case 5: /* Blink (less than 150 per minute) */ /* FALLTHRU */ case 6: /* Blink (150 per minute, or more) */ UIntSet(xw->flags, BLINK);'<br>xterm charproc.c, case CASE_SGR, SGR 25 (line 4494): 'case 25: /* reset 'blink' */ UIntClr(xw->flags, BLINK);' |
| `sgr_inverse_hidden_strike` | cells [{"row": 0, "col": 0, "attrs": ["inverse"]}, {"row": 0, "col": 1, "attrs": ["inverse", "hidden"]}, {"row": 0, "col": 2, "attrs": ["inverse", "hidden", "strike"]}, {"row": 0, "col": 3, "attrs": []}] | 1 | ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "7 negative image 8 concealed characters 9 crossed-out (characters still legible but marked as to be deleted)"<br>ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "27 positive image 28 revealed characters"<br>xterm charproc.c, case CASE_SGR, SGR 7, 8, 9 (line 4449): 'case 7: UIntSet(xw->flags, INVERSE); ... case 8: UIntSet(xw->flags, INVISIBLE); ... case 9: /* crossed-out characters */ UIntSet(xw->flags, ATR_STRIKEOUT);'<br>xterm charproc.c, case CASE_SGR, SGR 27, 28, 29 (line 4500): 'case 27: UIntClr(xw->flags, INVERSE); ... case 28: UIntClr(xw->flags, INVISIBLE); ... case 29: /* not crossed out */ UIntClr(xw->flags, ATR_STRIKEOUT);' |
| `sgr_attribute_off_codes` | cells [{"row": 0, "col": 0, "attrs": ["italic", "underline", "blink", "inverse", "hidden", "strike"]}, {"row": 0, "col": 1, "attrs": ["underline", "blink", "inverse", "hidden", "strike"]}, {"row": 0, "col": 2, "attrs": ["blink", "inverse", "hidden", "strike"]}, {"row": 0, "col": 3, "attrs": ["inverse", "hidden", "strike"]}, {"row": 0, "col": 4, "attrs": ["hidden", "strike"]}, {"row": 0, "col": 5, "attrs": ["strike"]}, {"row": 0, "col": 6, "attrs": []}] | 1 | ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "22 normal colour or normal intensity (neither bold nor faint) 23 not italicized, not fraktur 24 not underlined (neither singly nor doubly) 25 steady (not blinking)"<br>ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "27 positive image 28 revealed characters"<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 22 ⇒ Normal (neither bold nor faint), ECMA-48 3rd. Ps = 23 ⇒ Not italicized, ECMA-48 3rd. Ps = 24 ⇒ Not underlined, ECMA-48 3rd. Ps = 25 ⇒ Steady (not blinking), ECMA-48 3rd. Ps = 27 ⇒ Positive (not inverse), ECMA-48 3rd."<br>xterm charproc.c, case CASE_SGR, SGR 22 (line 4468): 'case 22: /* reset 'bold' */ UIntClr(xw->flags, BOLD); ... UIntClr(xw->flags, ATR_FAINT);'<br>xterm charproc.c, case CASE_SGR, SGR 23 (line 4478): 'case 23: /* not italicized */ ResetItalics(xw);'<br>xterm charproc.c, case CASE_SGR, SGR 24 (line 4485): 'case 24: UIntClr(xw->flags, UNDERLINE); ... UIntClr(xw->flags, ATR_DBL_UNDER);'<br>xterm charproc.c, case CASE_SGR, SGR 25 (line 4494): 'case 25: /* reset 'blink' */ UIntClr(xw->flags, BLINK);'<br>xterm charproc.c, case CASE_SGR, SGR 27, 28, 29 (line 4500): 'case 27: UIntClr(xw->flags, INVERSE); ... case 28: UIntClr(xw->flags, INVISIBLE); ... case 29: /* not crossed out */ UIntClr(xw->flags, ATR_STRIKEOUT);' |
| `sgr24_ends_every_underline_kind` | cells [{"row": 0, "col": 0, "attrs": ["double-underline"]}, {"row": 0, "col": 1, "attrs": []}, {"row": 0, "col": 2, "attrs": ["undercurl"]}, {"row": 0, "col": 3, "attrs": []}] | 1 | ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "22 normal colour or normal intensity (neither bold nor faint) 23 not italicized, not fraktur 24 not underlined (neither singly nor doubly) 25 steady (not blinking)"<br>ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "21 doubly underlined"<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 21 ⇒ Doubly-underlined, ECMA-48 3rd."<br>xterm charproc.c, case CASE_SGR, SGR 24 (line 4485): 'case 24: UIntClr(xw->flags, UNDERLINE); ... UIntClr(xw->flags, ATR_DBL_UNDER);'<br>kitty, Colored and styled underlines (https://sw.kovidgoyal.net/kitty/underlines/): "< ESC > [ 4 : 0 m # no underline < ESC > [ 4 : 1 m # straight underline < ESC > [ 4 : 2 m # double underline < ESC > [ 4 : 3 m # curly underline < ESC > [ 4 : 4 m # dotted underline < ESC > [ 4 : 5 m # dashed underline < ESC > [ 4 m # straight underline (for backwards compat) < ESC > [ 24 m # no underline (for backwards compat)" |
| `sgr_palette_foreground` | cells [{"row": 0, "col": 0, "fg": "0"}, {"row": 0, "col": 1, "fg": "7"}, {"row": 0, "col": 2, "fg": "8"}, {"row": 0, "col": 3, "fg": "15"}, {"row": 0, "col": 4, "fg": "default"}] | 1 | ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "30 black display 31 red display 32 green display 33 yellow display 34 blue display 35 magenta display 36 cyan display 37 white display"<br>ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "39 default display colour (implementation-defined)"<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 30 ⇒ Set foreground color to Black."<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 90 ⇒ Set foreground color to Black."<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 39 ⇒ Set foreground color to default, ECMA-48 3rd."<br>xterm charproc.c, case CASE_SGR, SGR 30-37 and 39 (line 4530): 'xw->sgr_foreground = (op - 30); ... case 39: if_OPT_ISO_COLORS(screen, { reset_SGR_Foreground(xw); });'<br>xterm charproc.c, case CASE_SGR, SGR 90-97 and 100-107 (line 4609): 'xw->sgr_foreground = (op - 90 + 8); ... xw->sgr_background = (op - 100 + 8);' |
| `sgr_palette_background` | cells [{"row": 0, "col": 0, "bg": "0"}, {"row": 0, "col": 1, "bg": "7"}, {"row": 0, "col": 2, "bg": "8"}, {"row": 0, "col": 3, "bg": "15"}, {"row": 0, "col": 4, "bg": "default"}] | 1 | ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "40 black background 41 red background 42 green background 43 yellow background 44 blue background 45 magenta background 46 cyan background 47 white background"<br>ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "49 default background colour (implementation-defined)"<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 40 ⇒ Set background color to Black."<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 100 ⇒ Set background color to Black."<br>xterm charproc.c, case CASE_SGR, SGR 40-47 and 49 (line 4572): 'xw->sgr_background = (op - 40); ... case 49: if_OPT_ISO_COLORS(screen, { reset_SGR_Background(xw); });'<br>xterm charproc.c, case CASE_SGR, SGR 90-97 and 100-107 (line 4609): 'xw->sgr_foreground = (op - 90 + 8); ... xw->sgr_background = (op - 100 + 8);' |
| `sgr_256_colors_both_forms` | cells [{"row": 0, "col": 0, "fg": "196"}, {"row": 0, "col": 1, "fg": "21"}, {"row": 0, "col": 2, "fg": "21", "bg": "46"}, {"row": 0, "col": 3, "fg": "21", "bg": "226"}] | 1 | xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 38 : 5 : Ps ⇒ Set foreground color to Ps , using indexed color."<br>xterm charproc.c, parse_extended_colors() (line 2162): '/* accept CSI 38 : 5 : 1 m */ /* accept CSI 38 : 2 : 1 : 2 : 3 m */ ... /* accept CSI 38 ; 5 : 1 m */ /* accept CSI 38 ; 2 : 1 : 2 : 3 m */ ... /* accept CSI 38 ; 5 ; 1 m */ /* accept CSI 38 ; 2 ; 1 ; 2 ; 3 m */'<br>xterm charproc.c, parse_extended_colors(), indexed color (line 2216): 'case 5: /* indexed color */ *colorp = values[0]; result = okIndexedColor(*colorp); break;' |
| `sgr_256_color_out_of_range_is_ignored` | cells [{"row": 0, "col": 0, "fg": "1"}] | 1 | xterm charproc.c, parse_extended_colors(), indexed color (line 2216): 'case 5: /* indexed color */ *colorp = values[0]; result = okIndexedColor(*colorp); break;'<br>xterm charproc.c, case CASE_SGR, SGR 38 (line 4537): 'This is more complicated than I'd like, but it should properly eat all the parameters for unsupported modes.' |
| `sgr_truecolor_all_forms` | cells [{"row": 0, "col": 0, "fg": "#010203"}, {"row": 0, "col": 1, "fg": "#040506"}, {"row": 0, "col": 2, "fg": "#070809"}, {"row": 0, "col": 3, "fg": "#0a0b0c"}, {"row": 0, "col": 4, "bg": "#0d0e0f"}] | 1 | xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 38 : 2 : Pi : Pr : Pg : Pb ⇒ Set foreground color using RGB values."<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "The color space identifier Pi is ignored."<br>xterm charproc.c, parse_extended_colors() (line 2162): '/* accept CSI 38 : 5 : 1 m */ /* accept CSI 38 : 2 : 1 : 2 : 3 m */ ... /* accept CSI 38 ; 5 : 1 m */ /* accept CSI 38 ; 2 : 1 : 2 : 3 m */ ... /* accept CSI 38 ; 5 ; 1 m */ /* accept CSI 38 ; 2 ; 1 ; 2 ; 3 m */'<br>xterm charproc.c, parse_extended_colors(), colorspace id (line 2168): 'values[n] = get_subparam(base, 2 + n + (have > 4));'<br>xterm charproc.c, parse_extended_colors(), direct color (line 2198): 'if ((values[0] >= 0 && values[0] < 256) && (values[1] >= 0 && values[1] < 256) && (values[2] >= 0 && values[2] < 256)) {' |
| `sgr_mixed_separator_forms` | cells [{"row": 0, "col": 0, "fg": "9"}, {"row": 0, "col": 1, "fg": "#010203"}] | 1 | xterm charproc.c, parse_extended_colors(), mixed forms (line 2173): '/* accept CSI 38 ; 5 : 1 m */ /* accept CSI 38 ; 2 : 1 : 2 : 3 m */'<br>xterm charproc.c, parse_extended_colors() (line 2162): '/* accept CSI 38 : 5 : 1 m */ /* accept CSI 38 : 2 : 1 : 2 : 3 m */ ... /* accept CSI 38 ; 5 : 1 m */ /* accept CSI 38 ; 2 : 1 : 2 : 3 m */ ... /* accept CSI 38 ; 5 ; 1 m */ /* accept CSI 38 ; 2 ; 1 ; 2 ; 3 m */' |
| `sgr_parameters_after_a_color_apply` | cells [{"row": 0, "col": 0, "attrs": ["bold"], "fg": "#010203"}] | 1 | xterm charproc.c, extended_colors_limit (line 2142): '#define extended_colors_limit(n) ((n) == 5 ? 1 : ((n) == 2 ? 3 : 0))'<br>xterm charproc.c, parse_extended_colors() (line 2162): '/* accept CSI 38 : 5 : 1 m */ /* accept CSI 38 : 2 : 1 : 2 : 3 m */ ... /* accept CSI 38 ; 5 : 1 m */ /* accept CSI 38 ; 2 : 1 : 2 : 3 m */ ... /* accept CSI 38 ; 5 ; 1 m */ /* accept CSI 38 ; 2 ; 1 ; 2 ; 3 m */' |
| `sgr_unsupported_color_spaces_are_consumed` | cells [{"row": 0, "col": 0, "attrs": [], "fg": "1", "bg": "2"}, {"row": 0, "col": 1, "attrs": [], "fg": "1", "bg": "2"}, {"row": 0, "col": 2, "attrs": [], "fg": "1", "bg": "2"}, {"row": 0, "col": 3, "attrs": [], "fg": "1", "bg": "2"}] | 1 | xterm charproc.c, extended_colors_limit (line 2142): '#define extended_colors_limit(n) ((n) == 5 ? 1 : ((n) == 2 ? 3 : 0))'<br>xterm charproc.c, parse_extended_colors(), other codes (line 2221): 'default: *colorp = -1; break; } ... *itemp = item; return result;'<br>xterm charproc.c, case CASE_SGR, SGR 38 (line 4537): 'This is more complicated than I'd like, but it should properly eat all the parameters for unsupported modes.' |
| `sgr_underline_color` | cells [{"row": 0, "col": 0, "underline_color": "196"}, {"row": 0, "col": 1, "underline_color": "#010203"}, {"row": 0, "col": 2, "underline_color": "21"}, {"row": 0, "col": 3, "underline_color": "#040506"}, {"row": 0, "col": 4, "underline_color": "default"}] | 4 | kitty, Colored and styled underlines (https://sw.kovidgoyal.net/kitty/underlines/): "< ESC > [ 58. .. m This works exactly like the codes 38, 48 that are used to set foreground and background color respectively."<br>kitty, Colored and styled underlines (https://sw.kovidgoyal.net/kitty/underlines/): "To reset the underline color (also previously reserved and unused): < ESC > [ 59 m" |
| `sgr_subparameters_on_other_codes_are_ignored` | cells [{"row": 0, "col": 0, "attrs": ["italic"]}, {"row": 0, "col": 1, "attrs": ["italic", "underline"]}] | 1 | xterm charproc.c, case CASE_SGR, sub-parameters (line 4384): 'Only SGR 38/48 accept subparameters, and in those cases the values will not be seen at this point. ... TRACE(("...unexpected subparameter in SGR\n")); item += skip; /* ignore this */ op = 9999; /* will never use this, anyway */' |
| `sgr_unknown_codes_are_ignored` | cells [{"row": 0, "col": 0, "attrs": ["bold", "underline"]}] | 1 | xterm charproc.c, case CASE_SGR, unknown codes (line 4641): 'default: /* later: skip += NPARAM; */ break;'<br>ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "26 (reserved for proportional spacing as specified in CCITT Recommendation T.61)" |
| `sgr_many_parameters_in_one_sequence` | cells [{"row": 0, "col": 0, "attrs": ["bold", "dim", "italic", "underline", "inverse", "hidden", "strike"], "fg": "1", "bg": "2"}] | 2 | ECMA-48 5th edition (June 1991), 8.3.117 SGR (https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf): "1 bold or increased intensity 2 faint, decreased intensity or second colour 3 italicized 4 singly underlined"<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 1 ⇒ Bold, VT100. Ps = 2 ⇒ Faint, decreased intensity, ECMA-48 2nd. Ps = 3 ⇒ Italicized, ECMA-48 2nd. Ps = 4 ⇒ Underlined, VT100."<br>xterm charproc.c, case CASE_SGR, SGR 7, 8, 9 (line 4449): 'case 7: UIntSet(xw->flags, INVERSE); ... case 8: UIntSet(xw->flags, INVISIBLE); ... case 9: /* crossed-out characters */ UIntSet(xw->flags, ATR_STRIKEOUT);' |

### 02-tabs.toml

| Case | Expected | P | Source quotes |
|---|---|---|---|
| `ht_moves_to_the_next_stop` | screen ["a       b       c"]; cursor [0, 17] | 2 | VT100 User Guide, chapter 3, Table 3-10 (https://vt100.net/docs/vt100-ug/chapter3.html): "HT 011 Move the cursor to the next tab stop, or to the right margin if no further tab stops are present on the line."<br>xterm tabs.c, TabReset() (line 68): 'places tabstops at only every 8 columns ... for (i = 0; i < MAX_TABS; i += 8) TabSet(tabs, i);'<br>xterm charproc.c, case CASE_TAB (line 3820): 'case CASE_TAB: /* tab */ TabToNextStop(xw);' |
| `ht_stops_at_the_last_column` | screen ["a        X"]; cursor [0, 9]; pending_wrap true | 2 | VT100 User Guide, chapter 3, Table 3-10 (https://vt100.net/docs/vt100-ug/chapter3.html): "HT 011 Move the cursor to the next tab stop, or to the right margin if no further tab stops are present on the line."<br>xterm tabs.c, TabNext() (line 104): 'returns the column of the next tabstop (or MAX_TABS - 1 if there are no more). ... A tabstop at col is ignored. ... return (MAX_TABS - 1);'<br>xterm tabs.c, TabToNextStop() (line 149): 'int next = TabNext(xw, xw->tabs, screen->cur_col); ... if (next > max) next = max; set_cur_col(screen, next); return (screen->cur_col > saved_column);' |
| `ht_with_pending_wrap_stays_at_the_margin` | screen ["abcde", "X"]; cursor [1, 1]; wrapped [0] | 1 | xterm tabs.c, TabToNextStop() (line 149): 'int next = TabNext(xw, xw->tabs, screen->cur_col); ... if (next > max) next = max; set_cur_col(screen, next); return (screen->cur_col > saved_column);'<br>xterm charproc.c, case CASE_TAB (line 3820): 'case CASE_TAB: /* tab */ TabToNextStop(xw);'<br>jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), row `HT`: "Both wrap to the next line when a wrap is pending; xterm stays at the margin." |
| `ht_does_not_erase` | screen ["abcdefghXj"]; cursor [0, 9] | 2 | VT100 User Guide, chapter 3, Table 3-10 (https://vt100.net/docs/vt100-ug/chapter3.html): "HT 011 Move the cursor to the next tab stop, or to the right margin if no further tab stops are present on the line."<br>xterm tabs.c, TabToNextStop() (line 149): 'int next = TabNext(xw, xw->tabs, screen->cur_col); ... if (next > max) next = max; set_cur_col(screen, next); return (screen->cur_col > saved_column);' |
| `cht_moves_forward_n_stops` | screen ["                X"]; cursor [0, 17] | 2 | VT510 RM, CHT (https://vt100.net/docs/vt510-rm/CHT.html): "The active position is moved to the character position corresponding to the following n-th horizontal tabulation stop."<br>xterm charproc.c, case CASE_CHT (line 3815): 'while ((count-- > 0) && (TabToNextStop(xw))) ;'<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps I Cursor Forward Tabulation Ps tab stops (default = 1) (CHT)."<br>xterm tabs.c, TabNext() (line 104): 'returns the column of the next tabstop (or MAX_TABS - 1 if there are no more). ... A tabstop at col is ignored. ... return (MAX_TABS - 1);' |
| `cbt_moves_back_n_stops` | screen ["        X"]; cursor [0, 9] | 2 | VT510 RM, CBT (https://vt100.net/docs/vt510-rm/CBT.html): "If an attempt is made to move the active position past the first character position on the line, then the active position stays at column one."<br>xterm charproc.c, case CASE_CBT (line 3806): 'while ((count-- > 0) && (TabToPrevStop(xw))) ;'<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CSI Ps Z Cursor Backward Tabulation Ps tab stops (default = 1) (CBT)."<br>xterm tabs.c, TabPrev() (line 127): 'returns the column of the previous tabstop (or 0 if there are no more). ... A tabstop at col is ignored.' |
| `cbt_stops_at_column_zero` | screen ["Xbcd"]; cursor [0, 1] | 2 | VT510 RM, CBT (https://vt100.net/docs/vt510-rm/CBT.html): "If an attempt is made to move the active position past the first character position on the line, then the active position stays at column one."<br>xterm tabs.c, TabPrev() (line 127): 'returns the column of the previous tabstop (or 0 if there are no more). ... A tabstop at col is ignored.' |
| `tbc_clears_the_stop_at_the_cursor` | screen ["                X"]; cursor [0, 17] | 2 | VT510 RM, TBC (https://vt100.net/docs/vt510-rm/TBC.html): "0 or none (default) The terminal only clears the tab stop at the cursor. 3 The terminal clears all tab stops."<br>xterm charproc.c, case CASE_TBC (line 4354): 'if ((value = GetParam(0)) <= 0) /* less than means default */ TabClear(xw->tabs, screen->cur_col); else if (value == 3) TabZonk(xw->tabs);'<br>xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 0 ⇒ Clear Current Column (default)." |
| `tbc3_clears_every_stop` | screen ["                             X"]; cursor [0, 29]; pending_wrap true | 2 | VT510 RM, TBC (https://vt100.net/docs/vt510-rm/TBC.html): "0 or none (default) The terminal only clears the tab stop at the cursor. 3 The terminal clears all tab stops."<br>xterm charproc.c, case CASE_TBC (line 4354): 'if ((value = GetParam(0)) <= 0) /* less than means default */ TabClear(xw->tabs, screen->cur_col); else if (value == 3) TabZonk(xw->tabs);'<br>xterm tabs.c, TabZonk() (line 183): 'clears all tabs ... memset(tabs, 0, sizeof(*tabs) * TAB_ARRAY_SIZE);'<br>xterm tabs.c, TabNext() (line 104): 'returns the column of the next tabstop (or MAX_TABS - 1 if there are no more). ... A tabstop at col is ignored. ... return (MAX_TABS - 1);'<br>xterm tabs.c, TabToNextStop() (line 149): 'int next = TabNext(xw, xw->tabs, screen->cur_col); ... if (next > max) next = max; set_cur_col(screen, next); return (screen->cur_col > saved_column);' |
| `tab_stops_survive_a_resize` | screen ["                        X"]; cursor [0, 25] | 1 | xterm charproc.c, VTRealize() (line 12817): 'TRACE(("VTRealize " TRACE_L "\n")); TabReset(xw->tabs);'<br>xterm charproc.c, VTReset() (RIS and DECSTR path) (line 14544): 'xtermShowPointer(xw, True); TabReset(xw->tabs); xw->keyboard.flags \|= MODE_SRM;'<br>xterm ptyx.h, MAX_TABS (line 3637): '#define TAB_ARRAY_SIZE (1024 / TAB_BITS_WIDTH) ... #define MAX_TABS (TAB_BITS_WIDTH * TAB_ARRAY_SIZE)'<br>xterm charproc.c, case CASE_TBC (line 4354): 'if ((value = GetParam(0)) <= 0) /* less than means default */ TabClear(xw->tabs, screen->cur_col); else if (value == 3) TabZonk(xw->tabs);' |
| `tbc3_then_grow_adds_no_stops` | screen ["                   X"]; cursor [0, 19]; pending_wrap true | 1 | xterm tabs.c, TabZonk() (line 183): 'clears all tabs ... memset(tabs, 0, sizeof(*tabs) * TAB_ARRAY_SIZE);'<br>xterm tabs.c, TabNext() (line 104): 'returns the column of the next tabstop (or MAX_TABS - 1 if there are no more). ... A tabstop at col is ignored. ... return (MAX_TABS - 1);'<br>xterm ptyx.h, MAX_TABS (line 3637): '#define TAB_ARRAY_SIZE (1024 / TAB_BITS_WIDTH) ... #define MAX_TABS (TAB_BITS_WIDTH * TAB_ARRAY_SIZE)' |
### Rulings of "Rules this plan implements"

Each is decided by the quotes of the cases named; no ruling has a quote that is not in a case file.

| Ruling | Value | Where its quotes are |
|---|---|---|
| Pending wrap, clearing set | CUU, CUD, VPR, CUF, CUB, CNL, CPL, CHA, HPA, VPA, CUP, HVP, DECSTBM, DECOM, IND, NEL, RI, ICH, DCH, IL, DL (inside the region), ED 0, EL 0, ECH and DECALN clear it (xterm `ResetWrap` call sites, fe8ad11) | the pending-wrap cases of `02-cursor`, `02-erase`, `02-esc` |
| Pending wrap, kept set | HT, CHT, ED 1, EL 1, EL 2, SU, SD, SGR, HTS, TBC, SO, SI, designate, DECSC, IL and DL outside the region | same files; HT in `02-tabs` |
| CBT clears the pending wrap | principle 3: xterm `TabToPrevStop` has no `ResetWrap`, so a wrap left mid-line would wrap from the wrong column; no Task 1 case asserts it, `cbt_clears_pending_wrap` in `tests/ops/tabs.rs` does | unit test only |
| Wraps flag | an erase clears a row's soft wrap only when it blanks the last column (principle 3); xterm's `ClearRight` clears it on every ECH | `02-erase` |
| VPR passes the bottom margin | VT510 VPR "stops at the last line"; xterm `CASE_VPR` uses `CursorSet` | `vpr_passes_the_bottom_margin` |
| IL and DL go to column 0; nothing happens outside the region | xterm `InsertLine`/`DeleteLine` | `02-edit` |
| DL at row 0 with full margins feeds history | design §5.4, inventory decision 9 (D2, R15) | `02-edit`, `02-scroll` |
| REP repeats only after printing | xterm resets `lastchar` on every non-printing return to ground | `02-edit` |
| DECALN resets SGR, origin and margins | xterm `CASE_DECALN` | `02-esc` |
| DECRC with nothing saved | VT510 DECRC: home, origin off, default pen, ASCII sets | `02-esc` |
| DECSC saves GL | xterm `CursorSave2` saves `curgl` | `02-esc` |
| `CSI s`/`CSI u` act only without parameters | xterm `only_default()`; engine gap R1 | `02-edit` |
| Tab stops: fixed array, TBC 3, column 0, resize | xterm `OkTAB` (`c > 0`), `TabReset` only at init and RIS (D3) | `02-tabs` |
| HT at the last column with a pending wrap | stays, wrap pending (xterm `TabToNextStop`) | `02-tabs` |
| DEC Special Graphics | 0x60-0x7E as `dec2ucs`; 0x5F blank (VT100 User Guide Table 3-9) | `02-esc` |
| SGR: underline styles, blink split, extended colors, ignored forms | kitty underline spec; xterm `extended_colors_limit` and `parse_extended_colors` | `02-sgr` |
| Style ids reused after a collection | design §5.5 leaves storage to the builder (D4, R17) | rustdoc on `StyleId` and `Styles` |

## Deviations from this plan

- **Case 8 `ind_scrolls_at_the_bottom_margin` is principle 3**, not 2: xterm's `xtermScroll` saves lines whenever the top margin is row 0, so the expected `scrollback = []` for region 1-2 follows inventory decision 9, not xterm. The case quotes both. No unit test changed.
- **Sources left out, not misquoted.** VT510 ICH ("normal character attribute") and DCH ("no visual character attributes") point away from the background-erase expectation of cases `ich_*` and `dch_*` (68, 70); those cases cite xterm's `bce`, `ClearCurBackground` and `ClearCells` (principle 1). Case 65 cites xterm's `ClearRight` clamp because the VT510 ECH page states none. The tension is for the owner's review.
- **R1:** `csi_s_with_a_parameter_does_not_save` stays a known failure (plan 01's CSI table passes no `Sequence`); its test assertions for `\e[1s` and `\e[1u` are dropped.
- **R2:** HT sets no tab-start bit (no `Row` primitive can); `ht_marks_a_blank_start_cell` is dropped and Task 5 adds 14 tests. D6 is therefore not implemented.
- **R3:** the `expect(dead_code, ...)` markers on items 02 started using were deleted, in the commit of first use.
- **R4:** `Charsets::is_ascii` and `translate` take `self` by value (clippy `trivially_copy_pass_by_ref`).
- **R5:** `ich_and_dch_repair_wide_pairs` last assertion expects `[a, ' ', ' ', ' ', b, c]`, not the plan's value.
- **R6:** `a_saved_pen_survives_a_collection` moved to Task 7; Task 4 tests the saved-cursor root in-module (`a_saved_cursors_pens_survive_a_collection`).
- **R7:** new tests that passed against stubs were shown failing by temporary mutation, not against a stub (Tasks 3-10; Task 3's and Task 6's in-module tests and Task 4's six collection tests the same way).
- **R8:** test counts: Task 2 adds 10, Task 4 adds 10 (one extra, `collect_ignores_ids_past_the_table`), Task 5 adds 14.
- **R9:** no `without` helper; `Attrs::difference` clears bits. **R10:** `Styles::len` counts live styles. **R11:** `TabStops` tests replaced and `resize` rewritten to D3. **R12:** restore with origin mode subtracts the top margin with `saturating_sub`. **R13:** this file is in scope. **R14:** `tests/ops/main.rs` has a `//!` doc. **R18-R23:** as the ledger records them; `TabStops` keeps its `Clone, Debug, PartialEq, Eq` derives, and `il_dl_outside_the_region_do_nothing` starts from a cursor that can hold a pending wrap (R21).
- **A `SavedCursor` re-export in `state/mod.rs`** carried a temporary `expect(unused_imports)` for Task 4's in-module test; Task 7 removed it.
- **Changes to plan 01's `state/` files, and a test rename.** (1) `SavedCursor` gained a `Default` derive in `state/screen.rs` (Task 7); no ruling covers it. (2) The `pub(crate) use screen::SavedCursor` re-export in `state/mod.rs` stays: it is used by `ops/cursor.rs`, not only a marker for Task 4's in-module test. (3) `sco_forms_share_the_slot_and_need_no_parameters` is named `sco_forms_share_the_slot` (`tests/ops/save.rs`): under R1 the parameter half is not asserted, so the old name would claim a check that is absent.
- **`ops/sgr.rs` split:** `collect_styles` and its test moved to the private `ops/sgr/collect.rs`; `sgr.rs` is 389 lines, every file under 400.
- **Final counts at this plan's head:** `scripts/check.sh` Passed: 1525, Failed: 0; `cargo test -p jetty-vt` Passed: 216, Failed: 0; `cargo test -p vt-diff` Passed: 58, Failed: 0; conformance "cases: 189, passing on jetty-vt: 184"; `uncovered.txt` 88 lines (148 - 60). The layering greps, the `Body: plan 02` and `body: plan 02` greps print nothing; the largest file among 02's `ops/*.rs` is `ops/sgr.rs` (under 400 lines; the style collection moved to the private `ops/sgr/collect.rs`).
