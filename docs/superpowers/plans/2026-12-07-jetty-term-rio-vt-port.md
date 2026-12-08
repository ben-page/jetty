# jetty-term on rio-vt: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `jetty-term` runs on `rio-vt` instead of `alacritty_terminal`, with its public API unchanged.

**Architecture:**
- Only `jetty-term`'s internals change: `term.rs`, `encode.rs`, `modes.rs` and `lines.rs`. No other crate names an emulator type: `jetty-server` and `jetty-pty` use only `TermState`, `TermEvent`, `DamageKind`, `RawRows`, `encode_rows`, `LineBase` and `sanitize_title`. The `grep` in Task 0 confirms this.
- Line tracking stops following a sentinel selection. It counts lines instead, from rio-vt's eviction counter.
- The spike's differential harness joins the workspace as `tools/vt-diff`. Its corpus runs as a test against a list of judged differences.

**Tech Stack:**
- Rust 1.100, edition 2024.
- `rio-vt` with `default-features = false`, at the exact version Task 0 picks.
- `alacritty_terminal` 0.26, used by `tools/vt-diff` only once Task 2 lands.

**Decision record:** [ADR-0018](../../adr/0018-rio-vt-for-emulation.md).

**Evidence:**
- [the spike results](2026-12-07-rio-vt-spike.md);
- upstream issues raphamorim/rio#2151 and #2152, and their fixes, PRs #2153 and #2154.

## Owner decisions — approved

The owner approved ADR-0018 and D1–D3 as recommended on 2026-12-07, and chose subagent-driven execution. Pre-flight still checks the facts each decision rests on; a fact that turns out false reopens its decision (stop and ask).

## Decisions (as approved)

- **D1. When the switch lands.** *Changed by the owner, 2026-12-07:* Task 1 landed (`01041ac`); Task 2 lands now on 0.5.32 with #2151 and #2152 as known regressions, pinned by two ignored tests. Task 3 moves to the fixed code in two steps: Step 0, the owner's fork branch `jetty/rio-vt-0.5.32-fixes` on `github.com/ben-page/rio` (`v0.5.32` plus both fixes) through `[patch.crates-io]` (done the same day); then Step 1, the upstream release. The text below is the original recommendation.
- **D1 (original).** *Recommended:* Task 1 lands as soon as it is done. Tasks 2–3 land together, once a `rio-vt` release contains #2153 and #2154 (ADR-0018 decision 5).
  - Until then, the branch waits and is rebased onto `main` before landing.
  - The cost: the branch can go stale, and `crates/jetty-term` is a file other plans touch (see Overlaps).
  - *Cheaper alternative:* land Task 2 on 0.5.32 with the two bugs as known regressions. Setting or resetting origin mode leaves the cursor in place (#2151), and lines blanked by a scroll, insert, delete or clear take the current inverse, underline or strikethrough (#2152). Plain background color erase already matches alacritty (final review).
- **D2. Fewer epoch changes.**
  - rio-vt 0.5.32 counts every line that leaves scrollback (`lines_evicted`). A reverse scroll there (`ESC M` at row 0, `CSI T`, `CSI L`) swaps screen rows only and leaves history alone (`Grid::scroll_down`, swap branch). So `lines_evicted() + history_size()` names history lines exactly across:
    - reverse scrolls;
    - clear screen, which pushes the screen into history;
    - clear scrollback and full reset, which add to the eviction count.
  - *Recommended:* advance the epoch only on these:
    - an alternate-screen switch (a different grid);
    - a column resize (reflow renumbers wrapped lines);
    - a rows-only shrink that discards non-blank rows.

    Rows on the live screen that a program rewrites in place keep their numbers, as a redraw already does today.
  - The cost: a selection over history now survives `ESC[2J` and reverse scrolls, where today it is dropped. That is the better result, but it is a visible change.
  - *Alternative:* keep today's epoch changes. Detecting them without the sentinel needs extra code, for no safety gain.
- **D3. Synchronized updates.**
  - rio-vt applies the bytes of a synchronized update (mode 2026) as they arrive, and only sets a mode. alacritty buffered them.
  - *Recommended:* while the update is pending, `take_damage` returns `DamageKind::None` and keeps its pending damage. So pushes to clients hold the previous frame.
  - The cost: a client that attaches during an update, or asks for a full refresh, gets the half-drawn frame. The next damage after the update ends replaces it, at the latest at the sync timeout.
  - *Alternative:* `TermState` buffers bytes itself while the mode is set, which is a second parse of the stream.

## Global Constraints

- **The public API of `jetty-term` stays as it is.** Same items and signatures; doc comments may change. No file outside `crates/jetty-term`, `tools/vt-diff`, the workspace `Cargo.toml`/`Cargo.lock` and docs changes.
- **The `rio-vt` dependency** is `rio-vt = { version = "=X.Y.Z", default-features = false }` in the workspace `[workspace.dependencies]`. Its `graphics` feature stays off (#56).
- **Turn grapheme clustering off by default** with `set_grapheme_clustering(false)` (ADR-0018 decision 2).
- **`osc.rs` stays** for OSC 7 and 133/633 (ADR-0018 decision 3). rio-vt's own handling of those sequences runs too, and its events for them are dropped.
- **Map rio-vt events as alacritty's were.** Title, reset title, PTY write and bell become the same `TermEvent`s. Everything else is ignored as today: clipboard, color queries and changes, size requests, cursor blinking, mouse cursor, Rio-app actions, progress, program status, notifications and command-finished. Each of those is a future feature with its own issue (#63 progress, #61 hyperlinks).
- **Judge every difference before calling it a bug.** Each difference `vt-diff` finds is judged against DEC's manuals (VT100, VT510), xterm, and at least one of tmux, kitty or Ghostty, before either engine is called wrong (ADR-0018 decision 6).
- **Standards hold**, from `docs/engineering/standards.md` and `docs/rules/core.md`:
  - no `unwrap` outside tests;
  - no allocation per cell or per frame on the snapshot path;
  - `scripts/check.sh` passes before every commit;
  - counts named in every claim ("Passed: N, Failed: 0").
- **Features first**: the only gate is `scripts/check.sh`. Throughput and memory figures are information for the next performance wave, not pass/fail.

## Review Focus

1. **Cursor while scrolled back.**
   - `Crosswords::cursor()` hides the cursor whenever the viewport is scrolled. Jetty's rule hides it only when it is off screen.
   - Expect the cursor to stay visible on a scrolled viewport that still shows it.
   - Pinned in Task 2: `cursor_stays_visible_when_scrolled_but_on_screen`.
2. **A full refresh during a synchronized update.**
   - Expect no damage until the update ends, then full damage covering every row (D3).
   - Pinned in Task 2: `sync_update_holds_damage_until_flushed`, plus `scroll_during_sync_update_holds_damage`.
3. **More than 65,536 distinct styles.**
   - Expect no panic and no lost text; the colors of the overflow fall back (ADR-0018 known limit).
   - Pinned in Task 2: `styles_past_the_cap_keep_text`.
4. **Erased and never-written cells.**
   - rio stores blank cells as NUL. A background-only cell has a content tag that is not a character.
   - Expect a space carrying the background.
   - Pinned in Task 2: `erased_cells_encode_as_spaces_with_background`.
5. **A wide character in the last column, and the cursor on its spacer.**
   - Expect the snapshot to skip the spacer and the cursor column to name the wide cell's first column.
   - Pinned in Task 2: `cursor_on_a_wide_spacer_reports_the_wide_cell`.

## Overlaps

- **The paused performance plan** (`2026-12-06-v1-performance.md`). Its Task 5 (C3 trims `term.rs`, `osc.rs`, `lines.rs`) and Task 8 (`encode.rs`, `benches/pipeline.rs`) touch the same files.
  - It is paused, and its resume rule already re-baselines after a rebase that changes `crates/jetty-term`.
  - C3's premise (the sentinel's cost) goes away with Task 2. Record that in its plan when it resumes, not here.
- **Feature plans in flight** (agent subsystem, git context, polish): check `git log main -- crates/jetty-term` before Task 2 and again before landing.

## File structure

| File | Change |
|---|---|
| `Cargo.toml` (workspace) | add `rio-vt`; keep `alacritty_terminal` (used by `tools/vt-diff`) |
| `tools/vt-diff/{Cargo.toml, src/main.rs, src/lib.rs, src/snap.rs, src/corpus.rs, tests/corpus.rs, verdicts.toml}` | new: the harness from the removed `spike/vt-eval` (restore it from git at `ba43231`), as a workspace tool |
| `crates/jetty-term/Cargo.toml` | `alacritty_terminal` out, `rio-vt` in |
| `crates/jetty-term/src/term.rs` | engine, event listener, damage, sync, cursor, text extraction |
| `crates/jetty-term/src/encode.rs` | `RawRow::fill` from rio rows and the grid's style table |
| `crates/jetty-term/src/modes.rs` | rio `Mode` and `CursorShape` |
| `crates/jetty-term/src/lines.rs` | rewritten: the eviction counter, no sentinel |
| `crates/jetty-term/src/tests.rs` | the rulings below, and new tests |
| `crates/jetty-term/benches/pipeline.rs` | the `bare` variant on rio-vt |
| `docs/engineering/standards.md` §1.2, `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` (emulator lines) | Task 3 |

---

### Task 0: Pre-flight

**Files:** this plan (a "Pre-flight" section under Results).

- [ ] **Step 1: Upstream state.** Run `gh pr view 2153 -R raphamorim/rio --json state,mergedAt`, the same for 2154, and `cargo search rio-vt --limit 1`.
  - Record the newest `rio-vt` version and whether it contains both fixes. Check the release's `CHANGELOG.md`, or `git log` in a clone at its tag.
  - Task 1 uses the newest version. Task 3 needs a version that contains both fixes.
- [ ] **Step 2: Confirm the claims this plan makes about the chosen version.** Read its source and record each as confirmed or changed:
  - `Crosswords::new(dimensions, cursor_shape, listener, window_id, route_id, scrollback)`;
  - `set_grapheme_clustering`, `lines_evicted`, `history_size`;
  - `synchronized_output`, `sync_update_deadline`, `end_sync_update`;
  - `damage`/`reset_damage`/`mark_fully_damaged`, `scroll_display`, `bounds_to_string(Pos, Pos)`;
  - `grid.cursor.pos`, `cursor_shape`;
  - the `EventListener::send_event(&self, RioEvent, WindowId)` signature;
  - the `RioEvent` variants `Title(usize, String)`, `ResetTitle`, `PtyWrite(usize, String)` and `Bell(usize)`;
  - `Grid::scroll_down` leaving history alone when scrollback exists (D2);
  - `performer::handler::Processor::advance`;
  - how a row's cells give their character, width, zero-width characters and style. Look at `Square`, `Grid::style_set` and the extras table, and record the accessor names Task 2 will use.

  A changed claim that touches D2 or D3 reopens that decision: stop and ask the owner.
- [ ] **Step 3: Encapsulation.** Run `grep -rn "alacritty\|rio_vt" --include=*.rs --include=Cargo.toml crates apps tools | grep -v "^crates/jetty-term/"`. Expected: only the workspace `Cargo.toml`.

### Task 1: `tools/vt-diff` in the workspace

**Files:** create `tools/vt-diff/*` (table above); modify the workspace `Cargo.toml` and `Cargo.lock`.

**Interfaces:**
- Produces:
  - the binary `vt-diff diff [FILE..] | fuzz SEED N | bench | mem <alacritty|rio> | dump FILE`, as in the spike, with `VT_SIZE=COLSxROWS` for file cases;
  - `vt_diff::run_corpus() -> Vec<(String, Vec<String>)>`, giving each case name with its difference lines (empty means the same);
  - the file `verdicts.toml`: one table per case that differs, with keys `case`, `verdict` (`rio-bug`, `alacritty-bug`, `policy` or `expected`), `evidence` (a source per reference consulted) and `upstream` (an issue URL or `""`).

  Task 2 uses none of these at compile time. They are the regression check.

- [ ] **Step 1: Move the harness.**
  - Bring `spike/vt-eval/src/{main.rs, snap.rs, corpus.rs}` across from git (`git show ba43231:spike/vt-eval/src/<file>`; the directory was removed after the spike), including the `VT_SIZE` override for file cases.
  - Logic moves to `lib.rs`, following standards §1.2's tool rule: typed errors, no `println!` outside `main.rs`. `main.rs` stays a thin composition root.
  - Both engines are workspace dependencies. rio runs with grapheme clustering off.
- [ ] **Step 2: Write the failing test.** In `tests/corpus.rs`, the test `corpus_differs_only_where_judged` runs `run_corpus()`. It asserts that the set of cases that differ equals the set of cases in `verdicts.toml`, and that every verdict has at least two `evidence` entries.
  - Run it with an empty `verdicts.toml`. Expected: FAIL, naming `styles_over_65536`, `reflow_narrow_then_wide` and `zwj_family_mode2027`.
  - Then add one case each for origin mode (`abc ESC[?6h` and `ESC[?6h … ESC[?6l` with a region) and for blank lines (the reproducers in #2152). Run again. Expected: FAIL, naming them too.
- [ ] **Step 3: Write the verdicts.** Take them from the spike results and from #2151/#2152.
  - The two rio bugs cite the VT100 User Guide and VT510 manual text, xterm `charproc.c`, and tmux or Ghostty.
  - The origin-mode verdict notes that alacritty is wrong on reset (it homes the cursor only on set).
  - Run the test. Expected: PASS, with the count of cases named.
- [ ] **Step 4: Run the gate.** Run `scripts/check.sh`; `cargo deny check` must accept `rio-vt` in the main workspace. Then run `cargo run -p vt-diff --release -- fuzz 1 500` and record the count of identical streams (information only).
- [ ] **Step 5: Commit.** `test(vt-diff): differential harness for rio-vt and alacritty_terminal as a workspace tool`. Land it (D1).

### Task 2: Swap the engine inside `jetty-term`

One compile unit: removing `alacritty_terminal` touches `term.rs`, `encode.rs`, `modes.rs` and `lines.rs` together.

**Files:** modify `crates/jetty-term/{Cargo.toml, src/term.rs, src/encode.rs, src/modes.rs, src/lines.rs, src/tests.rs, benches/pipeline.rs}`.

**Interfaces:**
- Consumes: the rio-vt items Task 0 confirmed.
- Produces: the unchanged public API. Internally, `LineTracker` gets the same method names, minus `install`. It takes `&Crosswords<Listener>` and has no sentinel.

**The specification is the existing `tests.rs`.** Every test passes unchanged except these rulings, each made in this commit with its reason in the test's comment:

| Test | Ruling |
|---|---|
| `sync_update_hidden_until_flushed` | becomes `sync_update_holds_damage_until_flushed` (D3): while pending, `take_damage` returns `None` even after `scroll`/`resize`; after `flush_sync`, it returns `Full` with every row |
| `epoch_changes_on_clear_reset_alt_screen_and_column_resize` | split (D2): `epoch_changes_on_alt_screen_and_column_resize` asserts as today for `?1049h`, `?1049l` and a column resize; `clear_and_reset_keep_the_epoch` asserts that for `ESC[2J`, `ESC[3J` and `ESC c` the epoch stays, and `scrolled == lines_evicted + history` stays consistent, so a history line's text, read with `text_between_abs` before and after, is the same or `None` |
| `text_between_abs_rejects_old_epoch_and_rotated_lines` | makes its new epoch with `ESC[?1049h` instead of `ESC[2J` |
| `reverse_scroll_at_top_bumps_the_epoch` | becomes `reverse_scroll_at_top_keeps_history_numbers`: same five sequences; the epoch and `scrolled` are unchanged, and every history line reads back the same text |
| `forward_then_reverse_scroll_in_one_feed_bumps_the_epoch` | becomes `forward_then_reverse_scroll_counts_exactly`: `scrolled` grows by 2, no epoch change |
| `known_limitation_mixed_scroll_at_full_history` | becomes `mixed_scroll_at_full_history_counts_exactly`: `scrolled` grows by 2, and every history line reads back the same text |
| `known_limitation_scroll_with_a_bottom_margin_renumbers_rows_below_it` | keep it, if it still describes rio-vt; if rio-vt no longer pushes region scrolls into history, rewrite it to the new behavior and say which in the `lines.rs` docs |
| `encode_rows_matches_screen` (insta snapshot) | must be unchanged; a changed snapshot is a finding to judge (Global Constraints), not a snapshot to accept |

- [ ] **Step 1: Write the new tests first.** Add them to `tests.rs`; they compile against the public API and run on alacritty before the swap.
  - The Review Focus tests:
    - `cursor_stays_visible_when_scrolled_but_on_screen`: 10x4 terminal, 30 lines, then `ESC[2;1H` (cursor at row 1). `scroll(1)` gives `visible == true` and `row == 2`; `scroll(10)` gives `visible == false`.
    - `scroll_during_sync_update_holds_damage`.
    - `styles_past_the_cap_keep_text`: 70,000 cells, each with a distinct truecolor fg, at 300x240 with scrollback 0. Every cell's character survives in `screen_text`, and nothing panics.
    - `erased_cells_encode_as_spaces_with_background`: `ESC[44m ESC[2J`, then decode row 0. Every cell is `" "`, with `bg == Color::Indexed(4)` and no other flags.
    - `cursor_on_a_wide_spacer_reports_the_wide_cell`.
  - `grapheme_cluster_only_after_mode_2027`: a ZWJ family emoji takes wcwidth cells by default. After `ESC[?2027h` it is one wide cell, with the rest as zero-width characters.
  - `decom_homes_the_cursor_on_set_and_reset` and `blank_lines_take_only_the_background`: the #2151 and #2152 reproducers. Assert the cursor (`(0,0)` after set and after reset, with and without a region), and the cell flags and backgrounds.

  Run `cargo test -p jetty-term` on alacritty and record which pass.
  - Expected to fail on alacritty: `grapheme_cluster_only_after_mode_2027`, because alacritty has no mode 2027; and `decom_homes_the_cursor_on_set_and_reset`, at the reset step.
  - The rest pass. Keep the record: it shows which new checks can fail.
- [ ] **Step 2: Swap the dependency and port the four files.**
  - `term.rs`:
    - The listener collects `RioEvent`s, as `Listener` does today.
    - `feed` advances rio's `Processor` on the `Crosswords`, then the line tracker, then the OSC scan.
    - `take_damage` follows D3.
    - `sync_deadline`, `flush_sync`: `sync_update_deadline`, then `end_sync_update` plus full damage.
    - `cursor` reads `grid.cursor.pos` and `cursor_shape`, not `Crosswords::cursor()` (Review Focus 1). It corrects a spacer column itself.
    - `text_between` uses `bounds_to_string`, as today.
  - `encode.rs`:
    - Read cells from the grid row. Resolve styles through the grid's style table: one lookup per cell, no allocation.
    - Map NUL and background-only cells to `' '` with the background.
    - Skip spacers. Cap zero-width characters at `MAX_ZEROWIDTH_PER_CELL`.
    - Map colors and flags as `style_of` does now. Every rio underline style becomes `flags::UNDERLINE`.
  - `modes.rs`: the same flags under rio's names. `MOUSE_REPORT_X10` (mode 9) stays unmapped, as it is unknown today.
  - `lines.rs`:
    - `scrolled = lines_evicted() + history_size()` of the active grid. Advance the epoch on the D2 triggers only.
    - Keep the module doc's safety property, and rewrite its rules and known limitations to match.
  - `benches/pipeline.rs`: the `bare` variant feeds rio's `Processor` on a `Crosswords<VoidListener>` built as `TermState` builds its own.
- [ ] **Step 3: Run the tests.** Run `cargo test -p jetty-term`.
  - Expected: every test passes except `decom_homes_the_cursor_on_set_and_reset` and `blank_lines_take_only_the_background` on 0.5.32. Mark those two `#[ignore = "rio-vt X.Y.Z: raphamorim/rio#2151"]` (or `#2152`); Task 3 removes the marks.
  - If the chosen version already has both fixes, they pass, and Task 3 shrinks to docs.
- [ ] **Step 4: Run the gate and gather information.**
  - Run `scripts/check.sh`, then `cargo test -p jetty-pty -p jetty-server`. These use `TermState` through real PTYs: shell integration, sync deadline, isolation. Name the counts.
  - If the 1-minute load average is under 1.0, run `cargo bench -p jetty-term --bench pipeline -- parse`, before (`main`) and after. Record the medians and `term_state / bare − 1` per case as information.
  - Run `vt-diff diff` and `fuzz 1 500` again; a new difference gets a verdict (Global Constraints).
- [ ] **Step 5: Commit.** `feat(jetty-term): run on rio-vt instead of alacritty_terminal (ADR-0018)`. Don't land yet (D1).

### Task 3: Upgrade to the fixed release, update docs, land

**Files:**
- modify: the workspace `Cargo.toml`/`Cargo.lock`, `crates/jetty-term/src/tests.rs`, `tools/vt-diff/verdicts.toml`, `docs/engineering/standards.md` (§1.2 `term/` line), the design spec's emulator lines (`2026-12-04-agent-terminal-design.md`: the "CHOSEN" line, the architecture box and the first-milestone line);
- delete: this plan, once its results are copied to the ADR (specs-and-plans "Retiring").

- [x] **Step 0: The fork build.** `[patch.crates-io] rio-vt = { git = "https://github.com/ben-page/rio", rev = … }` (branch `jetty/rio-vt-0.5.32-fixes`), `allow-git` for that repository in `deny.toml`, the two `#[ignore]` marks removed, and the verdicts updated as Step 1 describes (ADR-0018 decision 5).
- [ ] **Step 1: Upgrade.** Remove the `[patch.crates-io]` entry and the `allow-git` line. Set the `=` pin to the release that contains both fixes. Remove the two `#[ignore]` marks. Run `cargo test -p jetty-term`; expected: both pass. Run `cargo test -p vt-diff`: the origin-mode and blank-line cases now match alacritty, except the reset step of origin mode, where alacritty is wrong. Update their verdicts (`alacritty-bug` for the reset step), so the test passes.
- [ ] **Step 2: Docs.**
  - standards §1.2: `term/  # rio-vt wrapper, OSC 7 and 133/633 scan`.
  - The spec names `rio-vt`, with a pointer to ADR-0018.
  - ADR-0018's Consequences gain a line with the measured figures from Task 2, Step 4 (or NOT MEASURED).
- [ ] **Step 3: Issues.** Close #57, referencing ADR-0018. File "Drop jetty-term's OSC 7/133 scan once rio-vt surfaces the nonce and 633", with the conditions from ADR-0018 decision 3; the owner sets its milestone.
- [ ] **Step 4: Rebase, gate, land.** Rebase onto `main` and look at `git log main -- crates/jetty-term` for collisions. Run `scripts/check.sh` (name the counts), then `scripts/land.sh`. Report the sha it prints.

## Results

Executed 2026-12-07 with subagent-driven development: Tasks 1 and 2, a task review each, one fix round on Task 2, a whole-branch review and one fix wave. Task 1 landed as `01041ac`. Task 2 (dc89a32, 604da56, a994395, a6ecc63) lands on 0.5.32 under the changed D1. Task 3 waits for the fixed code: the owner's fork build, then a `rio-vt` release with #2153 and #2154. Task 3 Step 2 (standards, spec) was done with Task 2's landing.

### Pre-flight

- **Upstream** (as of 2026-12-07): the newest `rio-vt` is 0.5.32, and it contains neither fix. Issues #2151 and #2152 and PRs #2153 and #2154 are open. Tasks 1 and 2 use 0.5.32.
- **API claims for 0.5.32.** Every signature is confirmed. The changed meanings:
  - `Crosswords::new`: confirmed. `CrosswordsSize::new` takes columns first, and `WindowId::from(u64)` is a plain newtype.
  - `set_grapheme_clustering`: confirmed. Clustering is on by default, a full reset restores the configured default, and DECSET/DECRST 2027 still override it.
  - `lines_evicted`: **changed**. It counts only lines dropped from the ring: history over its cap, `clear_history` on `CSI 3J` and `ESC c`, and reflow overflow. So `lines_evicted + history_size` is the number of lines ever pushed into history. The count is per grid, and the alternate grid has its own.
    - A rows-only grow pulls lines back from history without counting them.
    - A grow larger than history and the cap together counts the blank rows it adds as evicted; `lines.rs` discounts them.
  - `synchronized_output`, `sync_update_deadline`, `end_sync_update`: confirmed, with three caveats.
    - The bytes of a synchronized update are applied as they arrive.
    - The 1000 ms timeout lives in rio's PTY loop, not in `Crosswords`, so `TermState` owns the deadline.
    - `end_sync_update` marks no damage, and `Crosswords::resize` ends a pending update.
  - `damage`: confirmed, with a change. The damage is per line, and the cursor's line is no longer marked (alacritty marked it), so `take_damage` adds the cursor's row itself.
  - `scroll_display`, `bounds_to_string(Pos, Pos)`: confirmed. `Pos` is `{row, col}`. `bounds_to_string` drops blanks at the end of each range.
  - `grid.cursor.pos`, `cursor_shape`: confirmed. `Crosswords::cursor()` hides the cursor on any scrolled viewport, so it is not used.
  - `EventListener::send_event(&self, RioEvent, WindowId)`: confirmed. Every method has a default body.
  - `RioEvent::{Title, ResetTitle, PtyWrite, Bell}`: confirmed, with a change. rio never sends `ResetTitle`: it emits `Title("")`, and only when the title changes.
  - `Grid::scroll_down` with scrollback: confirmed. It swaps screen rows only.
  - `Grid::scroll_up`: pushes into history if and only if the region top is 0, whatever the bottom margin, as in alacritty.
  - `performer::handler::Processor::advance`: confirmed. `Processor` is `Default`.
  - Cells:
    - `Square(u64)` gives `c()` (NUL when blank), `wide()` (`Narrow`, `Wide`, `Spacer`, `LeadingSpacer`), `is_bg_only()` and `extras_id_checked()` with `grid.extras_table`.
    - `Grid::style_of` resolves a style; it is safe on background-only cells.
    - The style id is a `u16`. Past `u16::MAX` styles, new styles get id 0.
- **Encapsulation:** no crate outside `crates/jetty-term` names `rio_vt` or `alacritty_terminal`. The workspace `Cargo.toml` and `tools/vt-diff` name both. `tools/jetty-latency-probe` mentions alacritty only as a terminal binary.

### Rulings

| Ruling | Reason | Cost if wrong |
|---|---|---|
| D2 and D3 stay as approved | every changed API detail is consistent with them | the D2/D3 tests fail and surface it |
| Clear screen, clear scrollback, a full reset and reverse scrolls keep the epoch (`clear_and_reset_keep_the_epoch`, `reverse_scroll_at_top_keeps_history_numbers`, `*_counts_exactly`); the alternate screen gives the new epoch in `text_between_abs_rejects_old_epoch_and_rotated_lines` | D2: the eviction count names lines exactly | a selection over history survives where it was dropped before |
| `sync_update_holds_damage_until_flushed`: no damage while pending, after a scroll or resize too; `Full` after `flush_sync` | D3 | a client attaching mid-update sees the half-drawn frame |
| A resize keeps a pending synchronized update and its deadline (`Handler::set_private_mode(SyncUpdate)` and the original start) | rio ends the update on resize, but D3 holds the frame | diverges from rio's own resize policy |
| The bottom-margin known limitation is kept | rio pushes into history exactly as alacritty did | none |
| `encode_rows_matches_screen` is unchanged | the snapshot did not change | none |
| `decom_homes_the_cursor_on_set_and_reset` and `blank_lines_take_only_the_background` are ignored until #2151 and #2152 ship | upstream bugs in 0.5.32 | Task 3 removes the marks |
| Titles over 255 bytes or with invalid UTF-8 are dropped: a known limitation, pinned by a test (#109) | rio's `MAX_TITLE_BYTES`; handling OSC 0/2 in Jetty would give two title sources (rio's title stack, and their order) | a long title leaves the old one shown |
| rio's `Title("")` becomes `ResetTitle`, so `ESC c` and an empty OSC 2 reset the title | kitty and WezTerm treat an empty title as a reset | an explicit empty title shows the default |
| The title pop test restores a different title | rio emits a title only when it changes | none |
| Copy drops blanks at the end of a range (block `" w\nd"`, stream `"hello"`) | rio's `bounds_to_string` trims; owning text extraction in Jetty was declined | a selection ending in written spaces loses them |
| Replies are allowlisted to the kinds alacritty 0.26 sent: DA1 rewritten to `ESC[?6c`; DA2 (carrying rio's version), DSR 5, CPR, DECRQM and `CSI 18 t` pass | "map rio events as alacritty's were"; rio's DA1 advertises sixel and OSC 52 | a useful later rio reply needs an explicit allow |
| Dropped replies: kitty keyboard (#108), kitty graphics and XTSMGRAPHICS (#56), XTVERSION and XTGETTCAP (they name Rio; Jetty answers as itself later), `CSI 16 t` (a 0x0 cell) | alacritty sent none of them | none known |
| `take_damage` damages the cursor's row on every report | rio dropped alacritty's cursor-line damage, so cursor-only and mode-only changes reached no client | none |
| `styles_over_65536` is a `policy` verdict | ADR-0018 accepts the limit | the owner wants it filed as a rio bug |
| Deferred minors go to #111, and fuzz differences to #110 | they can wait | delay only |

### Counts

- **Task 1:** 48 corpus cases, 8 that differ, all judged in `verdicts.toml`. `fuzz 1 500`: 350 of 500 streams identical.
- **Task 2, Step 1 on alacritty:** Passed 69, Failed 4.
  - `grapheme_cluster_only_after_mode_2027` and `decom_homes_the_cursor_on_set_and_reset` failed, as expected.
  - `scroll_during_sync_update_holds_damage` failed, not predicted: alacritty buffered the update.
  - `cursor_on_a_wide_spacer_reports_the_wide_cell` failed, not predicted: the old wrapper reported the spacer column.
- **Task 2, final** (after the fix wave):
  - `cargo test -p jetty-term`: Passed 82, Failed 0, Ignored 2.
  - `cargo test -p vt-diff`: Passed 1, Failed 0.
  - `cargo test -p jetty-pty -p jetty-server`: Passed 260, Failed 0, Ignored 1.
  - `scripts/check.sh`: exit 0, cargo test Passed 1250, Failed 0, Ignored 8.
- **Bench:** NOT MEASURED. The 1-minute load was 1.76 to 4.06 during the runs, and the bar is under 1.0.

### Follow-ups

#109 titles over 255 bytes; #110 triage of the fuzz differences; #111 deferred minors; #108 kitty keyboard flags at the port; Task 3 once a release contains #2153 and #2154.
