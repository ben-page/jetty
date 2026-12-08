# jetty-vt conformance corpus and runner: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `tools/vt-diff` runs a hand-written conformance corpus (expected results from the specs) against rio-vt and
alacritty_terminal, records each engine's known failures, and checks the corpus's coverage of the inventory's v1 rows.

**Architecture:**
- Three new library modules in `tools/vt-diff`: `inventory` (parses the inventory's markdown tables), `spec` (the
  case format and loader), `conformance` (runs a case on an engine and lists mismatches). The existing differential
  corpus (`corpus.rs`, `verdicts.toml`) is untouched.
- Cases are TOML files under `tools/vt-diff/corpus/`. Three data files sit beside them: `known-failures.toml`,
  `not-engine.toml` (empty) and `uncovered.txt` (a ratchet that shrinks as cases are added).
- `jetty-vt` does not exist yet; it joins as a third engine in the plan that creates it. This plan proves the corpus
  can fail: the first cases are bugs both engines share.

**Tech Stack:** Rust 1.100, edition 2024; `serde` and `toml` (workspace dependencies already, moved from
`[dev-dependencies]` to `[dependencies]` in `tools/vt-diff`); rio-vt (the owner's fork, as pinned) and
alacritty_terminal 0.26.

**Spec:** [`docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md`](../specs/2026-12-07-jetty-vt-engine-design.md)
(§6.1 ruling principles, §6.2 corpus), [the inventory](../specs/2026-12-07-vt-engine-inventory.md),
[ADR-0020](../../adr/0020-own-vt-engine.md).

## Global Constraints

- Work in a new worktree: `scripts/new-worktree.sh vt-conformance` (branch `plan/vt-conformance`). Land only when the
  owner asks.
- `tools/*` rules (standards §1.2): the library follows §2 in full (typed errors with `thiserror`, no `println!`,
  rustdoc on public items, workspace lints); only `src/main.rs` prints and may use `anyhow`.
- No new workspace dependency. `serde` and `toml` are already in `[workspace.dependencies]`.
- Every expected value is a ruling under design §6.1: each case lists `sources` (one source per entry, each a quote
  from the primary source with its URL or file and function) and `principle` (1-5).
- Expected values never come from rio-vt or alacritty output.
- Gate before every commit: `scripts/check.sh` (fmt, clippy `-D warnings`, `cargo test --workspace`, `cargo deny`).
  Report counts: "Passed: N, Failed: 0".
- Conventional Commits scoped `vt-diff`; commit as `Ben Page <744035+ben-page@users.noreply.github.com>`; stage by
  path.

## Review Focus

1. **A misspelled field in a case file** (for example `curser`) must be an error, not an expectation silently
   skipped. Pinned in Task 2 (`unknown_field_is_an_error`).
2. **A case that expects nothing** must be rejected, or it passes vacuously. Pinned in Task 2
   (`case_without_expectations_is_an_error`).
3. **A `screen` expectation with fewer or more lines than the case's rows** must be an error, not a partial compare.
   Pinned in Task 2 (`screen_line_count_must_match_rows`).
4. **An inventory key containing an escaped pipe** (`` `CSI < Pb ; Px ; Py M\|m` ``) must parse as one key. Pinned in
   Task 1 (`escaped_pipe_stays_in_the_key`).
5. **A `covers` entry that matches no inventory key** (a copy error) must fail the suite, or coverage is overstated.
   Pinned in Task 4 (`covers_name_inventory_keys`).

---

### Task 1: Parse the inventory

**Files:**
- Create: `tools/vt-diff/src/inventory.rs`
- Modify: `tools/vt-diff/src/lib.rs` (add `pub mod inventory;` and error variants)

**Interfaces:**
- Produces:
  - `pub enum Tier { V1, V2, V3, Wont }`
  - `pub struct Row { pub family: String, pub key: String, pub tier: Tier }`
  - `pub fn parse(markdown: &str) -> Result<Vec<Row>, Error>`
  - `pub const INVENTORY: &str` = `include_str!` of `../../docs/superpowers/specs/2026-12-07-vt-engine-inventory.md`
    (relative to `src/`, i.e. `concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/superpowers/specs/2026-12-07-vt-engine-inventory.md")`)
  - `Error::Inventory(String)` in `lib.rs`

Parsing rules: `family` is the text of the nearest preceding `## ` heading. Only tables whose header row starts with
`| Key |` are read; their 6th cell is the tier (`v1`, `v2`, `v3`, `won't`); the key is the 1st cell, trimmed, exactly as
written (backticks kept). Cells split on `|` not preceded by `\`. A tier cell with any other text is an error naming
the line. Duplicate keys are an error.

- [ ] **Step 1: Write the failing tests** (in-module `#[cfg(test)] mod tests`)

```rust
#[test]
fn reads_key_tables_only() {
    let md = "## Counts\n| Family | v1 |\n|---|---|\n| X | 1 |\n\n## CSI sequences\n\
              | Key | Name | rio | ala | xterm common? | Tier | Notes |\n|---|---|---|---|---|---|---|\n\
              | `CSI 1 J` | ED erase above | P | P | rare | v1 | note |\n";
    let rows = parse(md).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].family, "CSI sequences");
    assert_eq!(rows[0].key, "`CSI 1 J`");
    assert_eq!(rows[0].tier, Tier::V1);
}

#[test]
fn escaped_pipe_stays_in_the_key() {
    let md = "## Replies\n| Key | Name | rio | ala | xterm common? | Tier | Notes |\n|---|---|---|---|---|---|---|\n\
              | `CSI < Pb ; Px ; Py M\\|m` | SGR mouse | I | I | yes | v1 | |\n";
    assert_eq!(parse(md).unwrap()[0].key, "`CSI < Pb ; Px ; Py M\\|m`");
}

#[test]
fn bad_tier_and_duplicate_keys_are_errors() { /* "maybe" in the tier cell -> Err; the same key twice -> Err */ }

#[test]
fn the_real_inventory_agrees_with_its_counts_table() {
    // Parse INVENTORY; read the Counts table's "**Total**" row (v1, v2, v3, won't, rows) and assert the parsed
    // rows have exactly those totals per tier and in all.
}
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p vt-diff inventory`
Expected: compile error (`parse` not defined).

- [ ] **Step 3: Implement `parse` and `Tier`, `Row`, `INVENTORY`, `Error::Inventory`** as specified above.

- [ ] **Step 4: Run them and see them pass**

Run: `cargo test -p vt-diff inventory`
Expected: 4 passed, 0 failed.

- [ ] **Step 5: Gate and commit**

`scripts/check.sh`, then:
```bash
git add tools/vt-diff/src/inventory.rs tools/vt-diff/src/lib.rs
git commit -m "feat(vt-diff): parse the VT engine inventory's tables"
```

### Task 2: The case format and loader

**Files:**
- Create: `tools/vt-diff/src/spec.rs`
- Modify: `tools/vt-diff/src/lib.rs` (`pub mod spec;`, error variants), `tools/vt-diff/Cargo.toml` (move `serde`,
  `toml` to `[dependencies]`)

**Interfaces:**
- Produces:
  - `pub struct SpecCase { pub name: String, pub covers: Vec<String>, pub cols: usize, pub rows: usize, pub steps: Vec<SpecStep>, pub expect: Expect, pub sources: Vec<String>, pub principle: u8 }`
  - `pub enum SpecStep { Bytes(Vec<u8>), Resize(usize, usize) }`
  - `pub struct Expect { pub screen: Option<Vec<String>>, pub cursor: Option<(usize, usize)>, pub cells: Vec<CellExpect> }`
  - `pub struct CellExpect { pub row: usize, pub col: usize, pub text: Option<String>, pub attrs: Option<Vec<String>> }`
  - `pub fn unescape(s: &str) -> Result<Vec<u8>, String>`
  - `pub fn parse_file(name: &str, toml: &str) -> Result<Vec<SpecCase>, Error>`
  - `pub fn load_dir(dir: &Path) -> Result<Vec<SpecCase>, Error>` (every `*.toml` except `known-failures.toml` and
    `not-engine.toml`, sorted by file name; case names unique across files)
  - `pub const ATTR_NAMES: [(&str, u16); 9]`: `bold`, `italic`, `underline`, `inverse`, `dim`, `strike`, `hidden`,
    `double-underline`, `undercurl`, mapped to `snap::attr` bits
  - `Error::Spec { file: String, message: String }` in `lib.rs`

File format (serde with `deny_unknown_fields` on every table; this is the exact shape):

```toml
[[case]]
name = "ed1_cursor_row1_clears_row0"
covers = ["`CSI 1 J`"]
size = [5, 3]                                  # cols, rows
steps = [ { bytes = 'aaaaa\r\nbbbbb\r\nccccc\e[2;3H\e[1J' } ]  # or { resize = [cols, rows] }
principle = 2
sources = [
  "VT510 RM, ED (https://vt100.net/docs/vt510-rm/ED.html): <quoted sentence>",
  "xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps J: <quoted line>",
]
[case.expect]
screen = ["", "   bb", "ccccc"]                  # each row's text, trailing spaces trimmed; exactly `rows` lines
cursor = [1, 2]                                # row, col on the screen (0-based)
cells = [ { row = 0, col = 0, text = "X", attrs = ["double-underline"] } ]  # attrs: the exact set of ATTR_NAMES
```

Escapes in `bytes` (TOML literal strings, so TOML does no escaping): `\e` (0x1b), `\r`, `\n`, `\t`, `\\`, `\xNN` (two
hex digits). Anything else after `\` is an error. Validation in `parse_file`, each failure an `Error::Spec` naming the
file and case: at least one of `screen`, `cursor`, `cells`; `screen.len() == rows`; `covers` and `sources` non-empty;
`principle` in 1..=5; every `attrs` name in `ATTR_NAMES`; cell and cursor positions inside the size.

- [ ] **Step 1: Write the failing tests** (in-module)

```rust
#[test] fn unescape_handles_every_escape() {
    assert_eq!(unescape(r"a\e[1J\r\n\t\\\x7f").unwrap(), b"a\x1b[1J\r\n\t\\\x7f".to_vec());
}
#[test] fn unknown_escape_is_an_error() { assert!(unescape(r"\q").is_err()); assert!(unescape(r"\x4").is_err()); }
#[test] fn parses_the_documented_shape() { /* the TOML above -> one SpecCase with the values shown */ }
#[test] fn unknown_field_is_an_error() { /* `curser = [0, 0]` inside [case.expect] -> Err(Error::Spec{..}) */ }
#[test] fn case_without_expectations_is_an_error() { /* empty [case.expect] -> Err */ }
#[test] fn screen_line_count_must_match_rows() { /* size [5, 3] with 2 screen lines -> Err */ }
#[test] fn principle_sources_and_covers_are_required() { /* principle = 0, sources = [], covers = [] -> each Err */ }
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p vt-diff spec`
Expected: compile error.

- [ ] **Step 3: Implement the types, `unescape`, `parse_file`, `load_dir`** as specified; serde shapes are private
  (`RawFile { case: Vec<RawCase> }` and friends) and convert to the public types after validation.

- [ ] **Step 4: Run them and see them pass**

Run: `cargo test -p vt-diff spec`
Expected: 7 passed, 0 failed.

- [ ] **Step 5: Gate and commit**

```bash
git add tools/vt-diff/src/spec.rs tools/vt-diff/src/lib.rs tools/vt-diff/Cargo.toml Cargo.lock
git commit -m "feat(vt-diff): conformance case format and loader"
```

### Task 3: Run a case on an engine

**Files:**
- Create: `tools/vt-diff/src/conformance.rs`
- Modify: `tools/vt-diff/src/lib.rs` (`pub mod conformance;`)

**Interfaces:**
- Consumes: `snap::{Engine, Snap, Alacritty, Rio, attr}` (existing), `spec::{SpecCase, SpecStep, Expect, ATTR_NAMES}`.
- Produces:
  - `pub enum EngineKind { Alacritty, Rio }` with `pub const ALL: [EngineKind; 2]`, `pub fn name(self) -> &'static str`
    (`"alacritty"`, `"rio"`), and `fn build(self, cols: usize, rows: usize) -> Box<dyn Engine>` (scrollback
    `SCROLLBACK`)
  - `pub fn check(case: &SpecCase, engine: EngineKind) -> Vec<String>`: mismatches, empty when the case passes
  - `pub struct CaseResult { pub name: String, pub failures: Vec<(EngineKind, Vec<String>)> }`
  - `pub fn run(cases: &[SpecCase]) -> Vec<CaseResult>` (only engines with mismatches appear in `failures`)

Comparison rules: screen rows are the last `rows` lines of `Snap::lines`; a row's text is its cells' text joined with
spacer cells skipped, then trailing spaces trimmed. The cursor compares `(row, col)` with `Snap::cursor` (row as
`usize` from the screen top). A cell's `attrs` compares the set of `ATTR_NAMES` bits exactly (other bits ignored).
Each mismatch message names the field and shows expected and actual, for example
`screen row 0: expected "" got "aaaaa"`.

- [ ] **Step 1: Write the failing tests** (in-module)

```rust
#[test] fn a_plain_case_passes_on_both_engines() {
    // case: size 10x3, bytes "ab\r\ncd", screen ["ab", "cd", ""], cursor (1, 2)
    for e in EngineKind::ALL { assert_eq!(check(&case, e), Vec::<String>::new(), "{}", e.name()); }
}
#[test] fn a_wrong_expectation_is_reported() {
    // same bytes, screen ["ab", "XX", ""] -> one message starting "screen row 1"
}
#[test] fn attrs_compare_as_an_exact_set() {
    // bytes "\e[1;4mX": cell (0,0) attrs ["bold"] -> mismatch; ["bold", "underline"] -> pass, on both engines
}
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p vt-diff conformance`
Expected: compile error.

- [ ] **Step 3: Implement `EngineKind`, `check`, `run`.**

- [ ] **Step 4: Run them and see them pass**

Run: `cargo test -p vt-diff conformance`
Expected: 3 passed, 0 failed.

- [ ] **Step 5: Gate and commit**

```bash
git add tools/vt-diff/src/conformance.rs tools/vt-diff/src/lib.rs
git commit -m "feat(vt-diff): run conformance cases on rio-vt and alacritty_terminal"
```

### Task 4: The first cases, with known failures

**Files:**
- Create: `tools/vt-diff/corpus/c0.toml`, `tools/vt-diff/corpus/csi.toml`, `tools/vt-diff/corpus/sgr.toml`,
  `tools/vt-diff/corpus/modes.toml`, `tools/vt-diff/corpus/known-failures.toml`, `tools/vt-diff/tests/conformance.rs`
- Modify: `tools/vt-diff/src/conformance.rs` (add `pub fn load_known_failures(toml: &str) -> Result<Vec<KnownFailure>, Error>`
  and `pub struct KnownFailure { pub engine: String, pub case: String, pub reason: String }`)

**Interfaces:**
- Consumes: `spec::load_dir`, `conformance::{run, EngineKind}`, `inventory::{parse, INVENTORY}`.
- Produces: `known-failures.toml` shape: `[[failure]] engine = "rio" | "alacritty"`, `case = "<name>"`,
  `reason = "<one line: what the engine does instead>"` (`deny_unknown_fields`).

The cases (file, name, size, bytes, expectations, covers, principle). The expected values below are rulings this plan
proposes; Step 1 checks each against its sources.

| File | Name | Size | Bytes | Expect | Covers | P |
|---|---|---|---|---|---|---|
| c0 | `print_crlf` | 10x3 | `ab\r\ncd` | screen `["ab","cd",""]`, cursor (1,2) | `` `CR` ``, `` `LF` · `VT` · `FF` `` | 1 |
| csi | `cup_overwrite` | 10x3 | `abcdef\e[1;3HX` | screen `["abXdef","",""]`, cursor (0,3) | `` `CSI Ps ; Ps H` · `CSI Ps ; Ps f` `` | 2 |
| c0 | `autowrap_pending_then_print` | 5x3 | `abcdef` | screen `["abcde","f",""]`, cursor (1,1) | `Pending wrap`, `` `DECSET 7` `` | 2 |
| csi | `ed1_cursor_row1_clears_row0` | 5x3 | `aaaaa\r\nbbbbb\r\nccccc\e[2;3H\e[1J` | screen `["","   bb","ccccc"]`, cursor (1,2) | `` `CSI 1 J` `` | 2 |
| csi | `dch_past_right_edge` | 10x2 | `abcdefghij\e[1;8H\e[5P` | screen `["abcdefg",""]`, cursor (0,7) | `` `CSI Ps P` `` | 2 |
| csi | `cuu_stops_at_top_margin` | 10x6 | `\e[3;5r\e[4;1H\e[9AX` | screen row 2 `"X"`, all others `""`; cursor (2,1) | `` `CSI Ps A` ``, `` `CSI Pt ; Pb r` `` | 2 |
| modes | `lnm_lf_also_returns` | 10x3 | `\e[20hab\ncd` | screen `["ab","cd",""]`, cursor (1,2) | `` `SM 20` `` | 2 |
| modes | `decom_reset_homes_cursor` | 10x5 | `\e[2;4r\e[?6h\e[3;3H\e[?6lX` | screen `["X","","","",""]`, cursor (0,1) | `` `DECSET 6` `` | 2 |
| sgr | `sgr21_double_underline` | 10x2 | `\e[21mX` | cell (0,0) text `X`, attrs `["double-underline"]` | `` `SGR 21` `` | 1 |

Sources to quote (read each; quote the sentence that decides the value):
- `print_crlf`: xterm ctlseqs, C0 controls (CR, LF); VT510 RM, CR and LF.
- `cup_overwrite`: VT510 RM, CUP (https://vt100.net/docs/vt510-rm/CUP.html); xterm ctlseqs `CSI Ps ; Ps H`.
- `autowrap_pending_then_print`: VT510 RM, DECAWM (https://vt100.net/docs/vt510-rm/DECAWM.html); xterm ctlseqs
  `Ps = 7` under DECSET.
- `ed1_cursor_row1_clears_row0`: VT510 RM, ED (https://vt100.net/docs/vt510-rm/ED.html), Ps = 1; xterm ctlseqs
  `CSI Ps J`, `Ps = 1 ⇒ Erase Above`.
- `dch_past_right_edge`: VT510 RM, DCH (https://vt100.net/docs/vt510-rm/DCH.html); xterm ctlseqs `CSI Ps P`.
- `cuu_stops_at_top_margin`: VT510 RM, CUU (https://vt100.net/docs/vt510-rm/CUU.html), the top-margin rule; xterm
  ctlseqs `CSI Ps A`; VT510 RM, DECSTBM (it homes the cursor).
- `lnm_lf_also_returns`: VT100 User Guide, chapter 3, LNM (https://vt100.net/docs/vt100-ug/chapter3.html); VT510
  RM, LNM (https://vt100.net/docs/vt510-rm/LNM.html); xterm ctlseqs `Ps = 2 0 ⇒ Automatic Newline (LNM)`.
- `decom_reset_homes_cursor`: VT100 User Guide, chapter 3, DECOM ("The cursor is moved to the new home position when
  this mode is set or reset."); VT510 RM, DECOM; the existing `verdicts.toml` entries cite xterm `dpmodes`, tmux and
  Ghostty and may be reused.
- `sgr21_double_underline`: xterm ctlseqs SGR, `Ps = 2 1 ⇒ Doubly-underlined (ISO 6429)`; ECMA-48, 8.3.117 SGR,
  parameter 21.

Expected known failures (both engines fail the shared bugs; that is the proof these cases can fail):
- rio: `ed1_cursor_row1_clears_row0`, `lnm_lf_also_returns`, `sgr21_double_underline`.
- alacritty: those three, plus `dch_past_right_edge`, `cuu_stops_at_top_margin`, `decom_reset_homes_cursor`.

- [ ] **Step 1: Check every ruling against its sources.** Open each source above and copy the deciding sentence into
  the case's `sources` entry. If a source does not support the proposed expected value, stop and report to the owner
  with the quote; do not adjust the value to match an engine.

- [ ] **Step 2: Write the integration tests in `tools/vt-diff/tests/conformance.rs`**

```rust
fn corpus() -> Vec<SpecCase> { vt_diff::spec::load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("corpus")).unwrap() }

#[test] fn covers_name_inventory_keys() {
    // every covers entry of every case is the key of some inventory row (any tier); list the unknown ones in the panic
}
#[test] fn failures_match_known_failures() {
    // run(&corpus()); the set of (engine name, case name) failing == the set in known-failures.toml;
    // panic message lists unexpected failures with their mismatch messages, and stale entries; every reason non-empty;
    // every known-failure case exists in the corpus
}
#[test] fn corpus_loads() { /* load_dir succeeds and returns 9 cases (the loader checks names, principle, sources) */ }
```

- [ ] **Step 3: Write the corpus files with the nine cases, and an empty `known-failures.toml`** (a header comment
  explaining the shape only).

- [ ] **Step 4: Run and see the expected failures**

Run: `cargo test -p vt-diff --test conformance failures_match_known_failures`
Expected: FAIL, listing exactly the nine unexpected failures named above. If the list differs, stop: either a case
or an inventory claim is wrong. Find which from the sources (never from the engine), fix it, and report the change.

- [ ] **Step 5: Record the known failures** in `known-failures.toml`, one entry each, `reason` saying what the engine
  does instead (from the mismatch message), for example `"keeps row 0: its ED 1 loop starts at row 1 (> 1 guard)"`.

- [ ] **Step 6: Run the suite and see it pass**

Run: `cargo test -p vt-diff --test conformance`
Expected: 3 passed, 0 failed.

- [ ] **Step 7: Gate and commit**

```bash
git add tools/vt-diff/corpus tools/vt-diff/tests/conformance.rs tools/vt-diff/src/conformance.rs
git commit -m "test(vt-diff): first conformance cases; shared bugs fail on both engines"
```

### Task 5: Coverage ratchet and commands

**Files:**
- Create: `tools/vt-diff/corpus/not-engine.toml`, `tools/vt-diff/corpus/uncovered.txt`
- Modify: `tools/vt-diff/src/conformance.rs`, `tools/vt-diff/src/lib.rs` (`Command` variants),
  `tools/vt-diff/src/main.rs`, `tools/vt-diff/tests/conformance.rs`

**Interfaces:**
- Consumes: `inventory::{parse, INVENTORY, Tier}`, `spec::load_dir`.
- Produces:
  - `pub fn uncovered_v1(rows: &[Row], cases: &[SpecCase], not_engine: &[String]) -> Vec<String>`: keys of v1 rows
    named by no case's `covers` and not in `not_engine`, in inventory order
  - `pub fn load_not_engine(toml: &str) -> Result<Vec<String>, Error>`: shape `[[row]] key = "…"`,
    `reason = "…"` (`deny_unknown_fields`; reason non-empty); the file starts with no rows
  - `uncovered.txt`: one key per line, exactly the output of `uncovered_v1` for the committed corpus
  - `Command::Conformance` (`vt-diff conformance`: prints one line per case, `PASS` or the failing engines, then
    `cases: N, passing on rio: R, passing on alacritty: A`) and `Command::Uncovered` (`vt-diff uncovered`: prints
    `uncovered_v1`, one per line, for regenerating `uncovered.txt`)

- [ ] **Step 1: Write the failing tests**

```rust
// in-module, conformance.rs
#[test] fn uncovered_skips_covered_and_not_engine_rows() {
    // rows: A (v1), B (v1), C (v1), D (v2); a case covers A; not_engine = [C] -> ["B"]
}
// tests/conformance.rs
#[test] fn uncovered_list_is_current() {
    // uncovered_v1(INVENTORY rows, corpus, not-engine.toml) == lines of corpus/uncovered.txt;
    // the panic says: "run `cargo run -p vt-diff -- uncovered > tools/vt-diff/corpus/uncovered.txt`" and lists the
    // keys newly covered (to remove) and newly uncovered (a v1 row added to the inventory)
}
#[test] fn not_engine_rows_name_v1_inventory_keys() { /* every key in not-engine.toml is a v1 row's key */ }
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p vt-diff uncovered`
Expected: compile error.

- [ ] **Step 3: Implement `uncovered_v1`, `load_not_engine`, the two commands, and `not-engine.toml`** (header
  comment: rows here are v1 rows whose home is not the engine, each with a reason; design §6.2 expects it to stay
  empty or nearly so).

- [ ] **Step 4: Generate `uncovered.txt`**

Run: `cargo run -p vt-diff -- uncovered > tools/vt-diff/corpus/uncovered.txt`
Expected: the inventory's v1 count (193) minus the v1 keys the nine cases cover (12 keys), so 181 lines; check with
`wc -l`.

- [ ] **Step 5: Run and see them pass; print the summary**

Run: `cargo test -p vt-diff`, then `cargo run -p vt-diff -- conformance`
Expected: all vt-diff tests pass (name the count); the summary reads `cases: 9, passing on rio: 6, passing on
alacritty: 3`.

- [ ] **Step 6: Gate and commit**

```bash
git add tools/vt-diff/corpus/not-engine.toml tools/vt-diff/corpus/uncovered.txt tools/vt-diff/src tools/vt-diff/tests/conformance.rs
git commit -m "feat(vt-diff): v1 coverage ratchet and conformance commands"
```

### Not in this plan

Each arrives with the plan that first needs it (design §6.2): host-input and query steps; expectations on replies,
events, modes and scrollback; the `jetty-vt` engine arm; the tmux second-opinion command.

### Closing

- [ ] Write the plan's ruling list for the owner (design §6.1): the nine cases, each with its expected value,
  principle and deciding quote, appended to this plan under "Rulings for review".
- [ ] Report: commits, test counts, the conformance summary, and the ruling list. The branch lands only when the owner
  asks.

## Rulings for review

Design §6.1: every expected value below is a ruling from a primary source (VT510 RM and VT100 User Guide at
vt100.net, xterm ctlseqs and xterm.man, xterm source at ThomasDickey/xterm-snapshots fe8ad11, ECMA-48 5th edition),
never engine output. P is the principle (1-5). The VT510 RM has no CR or LF page; the VT100 User Guide Table 3-10 and
the VT510 LNM page stand in.

| Case | Expected | P | Deciding quote(s), with source |
|---|---|---|---|
| `print_crlf` | `["ab","cd",""]`, cursor (1,2) | 1 | ctlseqs: "CR Carriage Return (CR is Ctrl-M)." / "LF Line Feed or New Line (NL)."; xterm `CASE_VMOT` (charproc.c 3789): `xtermIndex(xw, 1)`, then CR only `if (xw->flags & LINEFEED)`; VT100 UG Table 3-10, CR: "Move cursor to the left margin on the current line."; VT510 LNM: "If LNM is reset, then the cursor moves to the current column on the next line when the terminal receives an LF, FF, or VT character." |
| `cup_overwrite` | `["abXdef","",""]`, cursor (0,3) | 2 | VT510 CUP: "This control function moves the cursor to the specified line and column."; ctlseqs: "CSI Ps ; Ps H Cursor Position [row;column] (default = [1,1]) (CUP)."; xterm `CASE_CUP` (3994): `CursorSet(screen, one_if_default(0) - 1, one_if_default(1) - 1, …)` |
| `autowrap_pending_then_print` | `["abcde","f",""]`, cursor (1,1) | 2 | xterm.man, autoWrap: "Specifies whether or not auto-wraparound should be enabled. This is the same as the VT102 DECAWM. The default is “true”."; DEC's default differs (VT510 DECAWM: "Default: No autowrap"), and xterm's resource default is a deliberate difference (§6.1 principle 2); xterm.man -aw: "Auto-wraparound allows the cursor to automatically wrap to the beginning of the next line when it is at the rightmost position of a line and text is output."; VT510 DECAWM: "If the DECAWM function is set, then graphic characters received when the cursor is at the right border of the page appear at the beginning of the next line."; xterm `dotext()`: "If screen->cur_col is less than next_col, we must have hit the right margin - so set the do_wrap flag." |
| `ed1_cursor_row1_clears_row0` | `["","   bb","ccccc"]`, cursor (1,2) | 2 | VT510 ED, Ps 1: "From the beginning of the display through the cursor"; VT100 UG ED, 1: "Erase from start of the screen to the active position, inclusive"; ctlseqs: "Ps = 1 ⇒ Erase Above."; xterm `ClearAbove()` (util.c 2079): `ClearBufRows(xw, 0, screen->cur_row - 1)` then `ClearLeft()`, which clears `cur_col + 1` cells |
| `dch_past_right_edge` | `["abcdefg",""]`, cursor (0,7) | 2 | VT510 DCH: "If Pn is greater than the number of characters between the cursor and the right margin, then DCH only deletes the remaining characters."; ctlseqs: "CSI Ps P Delete Ps Character(s) (default = 1) (DCH)."; xterm `DeleteChar()` (util.c 1992): `limit = right + 1 - cur_col; if (n > limit) n = limit;` |
| `cuu_stops_at_top_margin` | row 2 `"X"`, others `""`, cursor (2,1) | 2 | VT510 CUU: "The cursor stops at the top margin. If the cursor is already above the top margin, then the cursor stops at the top line."; VT100 UG CUU: "If an attempt is made to move the cursor above the top margin, the cursor stops at the top margin."; ctlseqs CUU headline; xterm `CursorUp()` (cursor.c 271): `min = (cur_row < top_marg) ? 0 : top_marg`; VT510 DECSTBM: "DECSTBM moves the cursor to column 1, line 1 of the page."; xterm `CASE_DECSTBM` (4824): `CursorSet(screen, 0, 0, …)` |
| `lnm_lf_also_returns` | `["ab","cd",""]`, cursor (1,2) | 2 | VT100 UG LNM: "The set state causes the LF to imply movement to the first position of the following line and causes the RETURN key to send the two codes (CR, LF)."; VT510 LNM: "If LNM is set, then the cursor moves to the first column on the next line when the terminal receives an LF, FF, or VT character."; ctlseqs: "Ps = 2 0 ⇒ Automatic Newline (LNM)."; xterm `ansi_modes()` case 20 sets `LINEFEED`, and `CASE_VMOT` then calls `CarriageReturn` |
| `decom_reset_homes_cursor` | `["X","","","",""]`, cursor (0,1) | 2 | VT100 UG DECOM: "The cursor is moved to the new home position when this mode is set or reset."; VT510 DECOM: "When DECOM is reset, the home cursor position is at the upper-left corner of the screen. The starting point for line numbers is independent of the margins."; xterm `dpmodes()` `srm_DECOM` (7691): `(*func)(&xw->flags, ORIGIN); CursorSet(screen, 0, 0, xw->flags);`; ctlseqs DECRST: "Ps = 6 ⇒ Normal Cursor Mode (DECOM), VT100." |
| `sgr21_double_underline` | cell (0,0) `X`, attrs `["double-underline"]` | 1 | ctlseqs: "Ps = 2 1 ⇒ Doubly-underlined, ECMA-48 3rd."; ECMA-48 5th ed. 8.3.117: "21 doubly underlined"; xterm `CASE_SGR` (under `#if OPT_WIDE_ATTRS`, on in standard builds) `case 21: /* doubly-underlined */` (4464): `UIntSet(xw->flags, ATR_DBL_UNDER);`, a separate flag from `UNDERLINE`, so the exact attribute set is `["double-underline"]` alone |
| `autowrap_pending_state` | `["abcde","",""]`, cursor (0,4) | 2 | Same quotes as `autowrap_pending_then_print`, with `CSI ? 7 h` sent first so the case does not rely on xterm's default: ctlseqs: "Ps = 7 ⇒ Auto-Wrap Mode (DECAWM), VT100."; xterm `dotext()`: "If screen->cur_col is less than next_col, we must have hit the right margin - so set the do_wrap flag." (the cursor stays on the last column, 4, with the wrap pending; nothing is printed on the next row); VT510 DECAWM: "If the DECAWM function is set, then graphic characters received when the cursor is at the right border of the page appear at the beginning of the next line." |

## Deviations from this plan

- rio-vt fails 5 cases, not 3: it shares alacritty's DCH bug and ignores the CUU top margin.
- The conformance summary is rio 4 and alacritty 3 as planned; with `autowrap_pending_state` (passing on both) it is
  rio 5 and alacritty 4.
- `corpus_loads` checks the corpus is non-empty instead of exactly 9 cases.
- The inventory's `CSI Ps P` rio column was corrected Y to P, and the `DECSET 6` note updated for the fork build.
- Extra loader validations: each step has exactly one of bytes/resize, size nonzero, positions inside the final size,
  resize nonzero.
- The pending-wrap state is checked through the cursor column (design §6.2 lists a pending-wrap field; a later plan
  adds it).
- The extra case `autowrap_pending_state`.
