# Render and Client Review Fixes Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Right-to-left characters are drawn in their own cells. The renderer's row selection and settings state are
tested in the gate without a GPU, and no test passes silently when a font or program is missing. The small render and
client findings of #226 are fixed.

**Architecture:**
- **RTL (#222).** The atlas's scratch buffer stops giving a line width to a paragraph that never wraps. One function.
- **Tests' fonts (#223).** One OFL monospace font is bundled for tests only. `Atlas` gains a constructor that takes
  the font database; `Atlas::new` becomes "system database, then that constructor". Gate tests use the bundled font
  alone and scan no system fonts.
- **CPU and GPU apart (#223).** `atlas.rs` is cut into `sheet.rs` (packing), `raster.rs`, `families.rs` and `atlas.rs`
  (cache and font state). `pipeline.rs` is cut into the GPU objects, a CPU state type with the settings setters, the
  grid renderer and the paint stamp. What a `prepare` call must rebuild becomes a function of CPU values.
- **`RenderShared` keeps its public methods**, so the split moves no `jetty-ui` call site.
- **Public surface (#226).** `GridView` hides its cells and dirty rows behind methods; renderers are keyed by a
  render-owned key; `lib.rs` re-exports the items other crates use and the modules go private.
- **Not changed:** the wire, the cell types the renderer reads (`DecodedCell`, `Style`, `Color`), GPU memory use, the
  swash cache, and what `font.family` unset selects.

**Tech Stack:** Rust 1.100, edition 2024; wgpu through egui-wgpu 0.38; cosmic-text 0.19 (and its `fontdb`); criterion
0.8. No new crate dependency. One new test asset, a font (decision 1).

**Spec:** issues #222, #223, #226 (read each with `gh issue view <n>`; the issue wins where this plan is silent).
Roadmap: `docs/superpowers/plans/2026-12-09-review-00-roadmap.md`. **Binding:** `docs/engineering/standards.md`
(§1.4, §2, §3), ADR-0024 (bundled assets), ADR-0027 (glyphs overflow their cells).

Where each bullet lands: #223 → Tasks 2, 3, 4, 10 (bench), 13. #226: eviction → 6; cursor → 5; `font.family` → 12;
overhang → 7; shader, box drawing → 8; `GridView` → 9; view key, cursor shape, exports, GPU harness → 10; stale docs →
3, 4, 7; `apps/client` → 11; the three questions → 12 and "Out of scope".

## Owner decisions taken by this plan

| # | Decision | This plan's choice | Cost of choosing otherwise |
|---|---|---|---|
| 1 | A font bundled for tests (roadmap D8) | Yes: one OFL 1.1 monospace regular face under `crates/jetty-render/testdata/fonts/`, licence beside it, one line in ADR-0024. Tests that need a second family, a ligature font or an emoji font are `#[ignore = "needs <family>"]`. | **No:** every font test becomes `#[ignore = "needs <family>"]`; the gate keeps only the font-free tests of Tasks 4 to 7. **More fonts:** bundling two more families would bring the fallback-order tests into the gate; a follow-up issue. |
| 2 | A test that lacks what it needs | It never prints and returns. It **fails**, naming what is missing. It is `#[ignore = "needs X"]` only where the gate cannot be expected to have X (a GPU, a font that is not bundled), and then fails when run with `--ignored` without X. One rule line in standards §3. | **Ignore everything optional:** the per-commit gate stops running the zsh and fish shell integration tests. **Keep skipping:** the counts stay untrustworthy (#223). |
| 3 | The cursor on a cell of its own colour | If the cursor colour's contrast against the cell's resolved background is below 1.5:1 (WCAG relative luminance), the cursor takes the cell's resolved foreground; if that fails too, black or white, whichever contrasts more. All three shapes. | **Inverse video cursor:** the glyph under the cursor must be recoloured, so every cursor move dirties two rows. **Nothing:** the cursor stays invisible on inverse blank cells in the default scheme. |
| 4 | `font.family` unset | The three texts say what happens today. No behaviour change. | **Resolve the system's monospace:** `fontdb` keeps only the first preferred name of the last `monospace` alias it read, installed or not, so keeping its alias is not `fc-match`. A true match needs libfontconfig (a new dependency) or an `fc-match` subprocess at window start, behind the platform seam. A follow-up issue (Task 12). |
| 5 | How far a glyph may leave its cells | A mask glyph's quad is clipped to its span plus one cell on each side (width and height). The bitmap bound `glyph_box_ok` stays. A new ADR refines ADR-0027. | **Keep 16 cells:** one cell with stacked combining marks can paint over 16 rows of other text. |

## Global Constraints

- Execute in its own worktree: `scripts/new-worktree.sh fix-render`. Never commit on `main`. The executing session
  does not land; the owner lands with `scripts/land.sh`.
- TDD: every new check is shown failing once before it is trusted. The gate is `scripts/check.sh`; report counts
  ("Passed: N, Failed: 0, Ignored: M"), never "tests pass". Every task leaves the gate green.
- Conventional Commits scoped by crate; stage by path. The commit that completes an issue says `Fixes #<n>`; earlier
  commits for the same issue say `Refs #<n>`.
- Keep a ledger of rulings (each deviation from this plan, the reason, the cost if wrong) and report it at the end.
- **Nothing allocates per cell or per frame on the render path** (standards §1.4): `prepare`, row building, the
  cursor, `GridView`'s writers and the eviction pass reuse their buffers. Each commit that touches them says in its
  body what was read to confirm it.
- `thiserror` in libraries; `anyhow` only in `apps/client`; no `unwrap`/`expect` outside tests.
- No wire change: `PROTO_VERSION` and the golden bytes are untouched. If a task seems to need one, stop and record a
  ruling.
- A refactoring commit (Tasks 3, 4) moves code and changes no test body beyond imports. Test counts before and after
  are equal and are recorded.
- The GPU tests stay `#[ignore = "needs a GPU"]`. After each of Tasks 2, 4, 5, 6, 7, 8 and 10 run
  `cargo test -p jetty-render --test gpu_smoke -- --ignored` (or plan 01's script for ignored tests, if
  `ls scripts | grep -i ignored` finds it) and record the counts. With no adapter, list the run as an owner-run check.
- GUI checks run sandboxed (new temp `XDG_RUNTIME_DIR`, `XDG_STATE_HOME`, `XDG_CONFIG_HOME`; screenshots on X11) and
  never touch the owner's live Jetty.
- `jetty-ui` is edited by plan 11 at the same time. Touch it only on the lines that name a render type or write a
  grid row. `apps/client/src/main.rs` is shared with plans 04, 05 and 08: edit only the functions Task 11 names.
- The repo is public. The font comes unmodified from its upstream release. Nothing else is copied in.

## Review Focus

1. **Bidirectional text beyond one Hebrew letter:** an Arabic letter, a base letter with a combining mark, bold and
   italic, and a 16-cell ligature run that must stay on one line. *Pinned in Task 1.*
2. **The cell under a cursor that does not move changes colour:** inverse video turns on, a selection or a search
   match covers it, the cursor sits on the spacer half of a wide character. *Pinned in Task 5.*
3. **An eviction with several terminals in one frame:** in the first, the middle or the last terminal prepared; a
   hidden terminal; an atlas that evicts on every pass. *Pinned in Task 6.*
4. **The Overview preview copies its rows every frame.** A row whose cells did not change must stay clean after the
   `GridView` change, or the preview rebuilds every row on every frame. *Pinned in Task 9.*
5. **A machine without the optional thing.** Each test that used to skip is shown failing (or listed as ignored) when
   its font, shell or git version is missing. *Pinned in Tasks 2 and 13.*

## Out of scope

- #224 (GPU memory, viewport-only rebuild, the swash cache, `PrepareStats`) and `Atlas::new` scanning system fonts on
  the UI thread (NOT MEASURED): **plan 19 perf**. The database constructor of Task 2 is the seam it will use.
- #225 (the launcher duplicated between `apps/client` and `apps/tray`): **plan 14 platform seam**.
- Render-owned cell and style types (the rest of #226's "input model" bullet): a follow-up issue. The conversion
  would sit on the grid-apply path, so plan 19 measures it first; plan 13 owns the wire types.
- Resolving the system's monospace font, device loss, and the GPU power preference: follow-up issues filed by Task 12.
- Running ignored tests from a script: **plan 01 gate**. Splitting `panes()`: **plan 17 ui app split**.
- Standards and README drift: **plan 12 docs**. This plan adds one rule line to standards §3 and nothing else there.

---

## Task 0: Pre-flight

The issues were read at `7bce084`. Confirm each claim at the executing commit. Where one no longer holds, record a
ruling and drop or shrink its task.

- [ ] Run `scripts/check.sh` before the first change. Record passed, failed and ignored counts.
- [ ] #222: `grep -n "set_size\|set_text" crates/jetty-render/src/atlas.rs`. `measure` must still give the scratch
  buffer a width and `shape_cell` no alignment. Find the pinned cosmic-text version in `Cargo.lock` and read how its
  `src/shape.rs` picks `align` and `start_x` for a right-to-left line.
- [ ] #223: `grep -rn "skipped" crates/jetty-render crates/jetty-server/tests crates/jetty-context/tests
  crates/jetty-ui/src/settings_dialog` lists every print-and-return site (eight at `7bce084`, one of them at the end
  of `gpu_smoke.rs`). `grep -n "ignore" crates/jetty-render/tests/gpu_smoke.rs` shows five. Read the fields of
  `RenderShared` and `GridRenderer` in `crates/jetty-render/src/pipeline.rs`.
- [ ] #226: read `Sheet::evict`, `cursor_instance`, `max_glyph_edge`, `glyph_instance`, `fs_main` in `shader.wgsl`,
  `GridView`, `crates/jetty-render/src/lib.rs`, `preview_key` in `crates/jetty-ui/src/overview/preview.rs`, and in
  `apps/client/src/main.rs` the functions `parse_args` and `main` (find them by name; the issue's line numbers are
  stale).
- [ ] Decision 4: read `load_fontconfig` in the pinned `fontdb` and `FontSystem::new_with_fonts` in cosmic-text. If
  `fontdb` now picks the first *installed* preferred family, record a ruling and ask the owner before Task 12.
- [ ] `grep -rn "jetty_render::" crates apps tools --include='*.rs' | grep -v '^crates/jetty-render/'` lists what
  other crates import (seven items at `7bce084`). Tasks 9 and 10 rely on that list.

## Task 1: Right-to-left glyphs are drawn in their own cell

**Issue:** #222. **Files:** Modify and test `crates/jetty-render/src/atlas.rs`.

**Requirement:** For any cell text, the glyph's x offset places its bitmap inside its own span, whatever the text's
direction. Left-to-right glyphs keep their offsets. A ligature run still shapes on one line.

**Tests** (in `atlas.rs`):
- `a_right_to_left_glyph_sits_in_its_cell`. State: an atlas on the default font, built as
  `changing_the_emoji_font_drops_cached_glyphs` builds it. It asserts a glyph came back (a machine where no font
  draws `א` fails, it does not pass) and that `offset[0]` and `offset[0] + src.w` lie within one cell width.
- Adversarial: an Arabic letter; `א` with a combining point; bold and italic; `a` and `M` with offsets equal to
  those before the fix; the run assertions of `a_font_without_ligatures_joins_nothing` still hold.

- [ ] Write the test. Run `cargo test -p jetty-render a_right_to_left_glyph_sits_in_its_cell`. Expect a failure
  with an offset near `8 * px` minus the advance. If it passes, the claim no longer holds: record a ruling.
- [ ] Fix `measure` (no line width, or an explicit left alignment in `shape_cell`; record which and why).
- [ ] Run the test, then `cargo test -p jetty-render`. Record counts.
- [ ] Commit: `fix(jetty-render): right-to-left glyphs are drawn in their own cell` with `Fixes #222`.

## Task 2: A bundled test font, and no test that skips

**Issue:** #223 (font tests, the golden, the policy). Decisions 1 and 2.

**Files:** Create `crates/jetty-render/testdata/fonts/<font>.ttf` and `OFL.txt` beside it. Modify
`docs/adr/0024-bundled-asset-licences.md` (one list line: tests only, not shipped), `docs/engineering/standards.md`
§3 (the rule of decision 2), `crates/jetty-render/src/atlas.rs`, `crates/jetty-render/src/grid.rs`,
`crates/jetty-render/tests/gpu_smoke.rs`.

**Requirement:**
- The font is SIL OFL 1.1, monospaced, has no programming ligatures, and draws Latin and one right-to-left script.
  Check Liberation Mono Regular first, then Cascadia Mono. Verify the licence text and the coverage yourself.
- No test in `jetty-render` that is not ignored reads the machine's fonts. `atlas_with`, `atlas_for` and
  `dejavu_atlas` return an `Atlas`, never an `Option`.
- A test that needs a family the bundle lacks is `#[ignore = "needs <family>"]` and fails when it is missing, as
  `jetbrains_mono_joins_arrows` does today.
- `MIXED_ROW_BEFORE_LIGATURES` holds no texel rect and no glyph pixel size. The test pins slot indices, kinds,
  colours and the fills that follow from `CellMetrics`; for a glyph slot it pins that the quad is the one the
  atlas's own `GlyphInfo` gives.
- `italic_overhang_shows_over_the_next_cells_background` fails when no candidate overhangs; it prints nothing.
- Task 1's test moves to the bundled font.

**Tests:** `the_test_atlas_holds_only_the_bundled_family` (its `font_families()` lists one family);
`a_missing_family_fails_the_test` (`#[should_panic]`: the helper asked for `"No Such Family 7f3a"`, the name
`missing_primary_resolves_to_the_face_that_draws_latin` already uses). Adversarial: bold and italic with one regular
face; a character the font lacks; the emoji tests, which need only the cache.

**Interfaces:** an `Atlas` constructor that takes a `fontdb::Database` (Tasks 4 to 7 and plan 19 use it), and a
`#[cfg(test)]` helper that builds the test atlas. Record both names in the ledger.

- [ ] Fetch the font from its upstream release. Record URL, version and sha256 in the commit body. With no network
  or no font that meets the requirement, stop and ask the owner; do not substitute another licence.
- [ ] Write the two tests. Run `cargo test -p jetty-render the_test_atlas`. Expect a compile error: no constructor.
- [ ] Add the constructor and the helper; move every font test to it or mark it ignored; replace the golden.
- [ ] Run `cargo test -p jetty-render`. Record passed and ignored counts; name each newly ignored test.
- [ ] Commit: `test(jetty-render): a bundled font for tests; a missing font fails or is ignored` with `Refs #223`.

**If the owner says no to decision 1:** skip the font and the constructor's use in tests. Every font-dependent test
becomes `#[ignore = "needs <family>"]` with an `expect`. The rest of this task stands.

## Task 3: Cut `atlas.rs` into packing, rasterising, families and the cache

**Issue:** #223 (structure); #226 (stale `atlas.rs` module doc).

**Files:** Create `crates/jetty-render/src/sheet.rs`, `raster.rs`, `families.rs`. Modify `atlas.rs`, `lib.rs`.

**Requirement:** `Sheet` and `Rect` live in `sheet.rs` with no font type in scope. Turning shaped glyph images into
one RGBA bitmap lives in `raster.rs` as functions under 100 lines each. `FontFamilies` lives in `families.rs`.
`atlas.rs` keeps the cache and font state. The module doc no longer says the atlas "is exercised by the app/screenshot
checks". Behaviour and public paths are unchanged (re-export where a path moved).

**Tests:** none new. The existing tests move with their code.

- [ ] Record `cargo test -p jetty-render` counts. Move the code. Run again: the counts are equal.
- [ ] Commit: `refactor(jetty-render): atlas.rs split into sheet, raster, families and the cache` with `Refs #223`.

## Task 4: CPU state apart from GPU handles; "what rebuilds" is a function

**Issue:** #223 (the `prepare` path, structure); #226 (`color_epoch` is misnamed).

**Files:** Modify `crates/jetty-render/src/pipeline.rs` (cut into the GPU objects, the CPU state, the grid renderer
and the paint stamp; file names are yours), `lib.rs` (drop `clippy::too_many_lines` from the crate-wide allow).

**Requirement:**
- A CPU type holds the atlas, palette, cursor shape, opacity, ligature planner and the settings epoch, with the
  setters. It is built without a device. The issue calls it `RenderState`; egui-wgpu has a type of that name, so
  choose another and record it. The epoch is renamed for what bumps it (colours, cursor shape, opacity, ligatures).
- A second CPU type holds what `GridRenderer` remembers between frames (dimensions, viewport, seen epoch, last
  selection, last search highlights, last cursor, capacity). One method takes the grid and the epoch and answers:
  full rebuild or not, the sorted unique rows to rebuild, whether the cursor is rewritten, the capacity needed.
- `GridRenderer` and `RenderShared` hold those plus GPU handles. Their public methods keep their signatures.
- No function in the crate needs the `too_many_lines` allow.

**Tests** (no device, no font; grids from `GridView::new`, selections as `selection_spans_per_row` builds them):
`a_setter_bumps_the_epoch_only_on_a_change` (each setter; NaN opacity; the same value twice);
`first_frame_rebuilds_every_row`; `a_clean_frame_rebuilds_nothing`; `a_new_epoch_dimension_or_viewport_rebuilds_all`;
`a_selection_change_marks_old_and_new_rows`; `a_search_change_marks_old_and_new_rows`;
`dirty_rows_are_sorted_unique_and_inside_the_grid`; `growth_forces_a_full_rebuild`;
`an_inconsistent_grid_draws_nothing_then_rebuilds_all` (state as in `mismatched_grid_does_not_panic`);
`the_cursor_is_rewritten_when_it_moves_or_its_cell_turns_wide`. Adversarial: a selection ending below the last row;
a row index past the grid in the dirty list; a 0 by 0 grid; duplicates. `until_stable_tests` stay.

- [ ] Write the tests against the two types. Run `cargo test -p jetty-render a_setter_bumps`. Expect a compile error.
- [ ] Cut the file. Run the new tests, then `cargo test -p jetty-render` and `cargo test -p jetty-ui`. Record counts.
- [ ] Commit: `refactor(jetty-render): CPU state apart from GPU handles; row selection is tested without a device`
  with `Refs #223`.

## Task 5: The cursor stays visible on a cell of its own colour

**Issue:** #226 (cursor). Decision 3. **Files:** Modify `crates/jetty-render/src/grid.rs`, `color.rs`, and the grid
renderer's CPU type from Task 4.

**Requirement:** Decision 3, for block, beam and underline. The background compared is the one drawn: after
`Palette::resolve` and `cell_bg` (selection and search tints). The cursor instance is rewritten whenever the colours
of the cell under it change, not only when the cursor moves.

**Tests:** in `grid.rs`, state from `draw`, `cursor`, `metrics` and `styled`:
`the_cursor_contrasts_with_an_inverse_blank_cell` (default scheme, where `cursor` equals `foreground`; all three
shapes); `the_cursor_keeps_its_colour_where_it_already_contrasts`. In Task 4's tests:
`the_cursor_is_rewritten_when_its_cell_changes_colour`. Adversarial: Review Focus 2; a cell whose foreground equals
its background; a scheme whose cursor equals its background; a hidden cursor; a cursor outside the grid.

- [ ] Write the tests. Run `cargo test -p jetty-render the_cursor_contrasts`. Expect the cursor quad's colour to
  equal the cell's background.
- [ ] Implement. No allocation: the cell's colours are read from the row already in the grid.
- [ ] Run `cargo test -p jetty-render`. Record counts.
- [ ] Commit: `fix(jetty-render): the cursor contrasts with the cell under it` with `Refs #226`.

## Task 6: An eviction rebuilds every terminal prepared in the frame

**Issue:** #226 (eviction). **Files:** Modify `crates/jetty-render/src/sheet.rs`, the renderer and `RenderResources`
in `jetty-render`; `crates/jetty-ui/src/app/view.rs` and `crates/jetty-ui/src/app/overview.rs` (the `res.prepare`
loops only).

**Requirement:** No frame is painted in which a terminal prepared in that frame points at evicted texel rects.
`RenderResources` can say, from CPU values, whether any renderer prepared since the last check is behind the shared
epoch. The app repeats its prepare pass while that is true, at most `MAX_REBUILD_PASSES` times, then requests a
repaint. After an eviction the GPU texture holds no stale texel inside or next to a live rect; upload the least that
guarantees it and record the choice.

**Tests:** `an_eviction_marks_earlier_prepared_renderers_stale` (two of Task 4's CPU renderer states on one shared
state; the epoch bumped as `glyph_cache_is_bounded` bumps it); `eviction_leaves_no_stale_texel_beside_a_live_rect`
(a small sheet as `atlas_grows_when_full_and_marks_dirty_rect_only` builds it). Adversarial: Review Focus 3; a
renderer removed during the frame.

- [ ] Write the tests. Run `cargo test -p jetty-render an_eviction_marks`. Expect a compile error, then a failure.
- [ ] Implement in `jetty-render`, then the two loops. The loop allocates nothing.
- [ ] Run `cargo test -p jetty-render` and `cargo test -p jetty-ui`. Record counts.
- [ ] Commit: `fix(jetty-render,jetty-ui): an atlas eviction rebuilds every terminal prepared in the frame` with
  `Refs #226`.

## Task 7: A glyph leaves its cells by one cell at most

**Issue:** #226 (overhang; stale `ligature.rs` doc). Decision 5. **Files:** Modify `crates/jetty-render/src/grid.rs`,
`ligature.rs` (module doc: a run is drawn unclipped in its first cell's slot). Create `docs/adr/NNNN-…md` (take the
next free number when the branch lands); set ADR-0027's status line to say it is refined.

**Requirement:** Decision 5. Position, size and UVs are clipped together, so the visible part is not stretched. Color
glyphs still scale to fit. A ligature run's span is its run length.

**Tests** (in `grid.rs`, state from `a_glyph_wider_than_its_cell_is_drawn_whole`, which must still pass):
`an_overhang_past_one_cell_is_clipped`. Adversarial: ink exactly one cell past the edge (kept whole); overhang on
the left and above (negative offsets); a wide cell; a 16-cell run with ink inside its span; a bitmap 16 cells tall.

- [ ] Write the test. Run `cargo test -p jetty-render an_overhang_past_one_cell`. Expect the whole bitmap's size.
- [ ] Implement; write the ADR; fix the doc. Run `cargo test -p jetty-render`. Record counts.
- [ ] Commit: `fix(jetty-render): a glyph's overhang is clipped one cell past its span` with `Refs #226`.

## Task 8: The shader obeys the uniformity rule; box drawing fits its slots

**Issue:** #226 (shader; box drawing). **Files:** Modify `crates/jetty-render/src/shader.wgsl`, `grid.rs`,
`boxdraw.rs`.

**Requirement:** The fragment shader samples with an explicit level (the atlas has one mip level), so it is valid
with the uniformity check on. Every character `box_segments` knows has at most `GLYPH_SLOTS` segments.

**Tests:** `every_box_character_fits_its_glyph_slots` walks every `char` and checks each `Some`. For the shader,
first find out whether `egui_wgpu::wgpu` re-exports naga's WGSL parser and validator at the pinned version. If it
does: `the_shader_passes_the_uniformity_check` validates `shader.wgsl` with that check on. If not: the test asserts
the source has no implicit-level sample, and the GPU run covers the rest; record the ruling.

- [ ] Write both tests. Run `cargo test -p jetty-render the_shader`. Expect a failure naming `textureSample`.
  If the box test fails, raise `GLYPH_SLOTS` or merge segments and record a ruling.
- [ ] Fix the shader. Run `cargo test -p jetty-render` and the GPU tests. Record counts.
- [ ] Commit: `fix(jetty-render): the fragment shader samples at an explicit level` with `Refs #226`.

## Task 9: `GridView` marks its own dirty rows

**Issue:** #226 (`GridView`). **Files:** Modify `crates/jetty-render/src/grid.rs`, `benches/prepare.rs`,
`tests/gpu_smoke.rs`; in `jetty-ui`: `src/term_view.rs`, `src/term_view/overlay.rs`, `src/overview/preview.rs`,
`src/term_view/tests.rs`, `src/overview/overlay_tests.rs`, `benches/grid_apply.rs`.

**Requirement:** `cells`, `dirty_rows`, `cols` and `rows` are private. A writer gets a row's cells through one
method that marks the row; there is no way to write a cell without marking its row. Reading a row marks nothing.
Tests can read the dirty rows and mark the grid clean. An out-of-range row gives an empty slice and marks nothing.

**Tests:** `writing_a_row_marks_it`, `reading_a_row_marks_nothing`, `a_row_past_the_grid_marks_nothing` in
`grid.rs`. The existing `partial_update_rewrites_only_changed_rows`, `same_size_full_update_reuses_cell_buffers`
(`term_view/tests.rs`) and `preview_grid_copies_the_rows_that_fit` (`overview/overlay_tests.rs`) keep their
assertions: the last one pins Review Focus 4. Adversarial: a resize between two writes; the overlay lifted and
drawn on the same row.

- [ ] Write the three tests. Run `cargo test -p jetty-render writing_a_row_marks_it`. Expect a compile error.
- [ ] Change `GridView`, then each writer. No writer allocates.
- [ ] Run `cargo test -p jetty-render` and `cargo test -p jetty-ui`. Record counts.
- [ ] Commit: `refactor(jetty-render,jetty-ui): GridView marks the rows its writers touch` with `Refs #226`.

## Task 10: A render-owned key, a three-shape cursor, a small public surface, one GPU harness, a CPU bench

**Issue:** #226 (input model, exports, GPU harness); #223 (benches).

**Files:** Modify `crates/jetty-render/src/lib.rs` and the modules; `benches/prepare.rs`; `tests/gpu_smoke.rs`;
`Cargo.toml` of the crate (the new bench). Create `crates/jetty-render/benches/build_row.rs` and one shared harness
file used by the bench and the test. In `jetty-ui`: the `use jetty_render::…` lines, `src/overview/preview.rs`
(`preview_key`), and the call sites of `prepare`, `remove` and `TermCallback`.

**Requirement:**
- Renderers are keyed by a type `jetty-render` owns, with the Overview preview a value no terminal can have.
  `TerminalId::from(u64::MAX)` is gone.
- The configured cursor shape is an enum of block, beam and underline; "unset" cannot be stored as the default.
- `lib.rs` re-exports exactly what other crates use (Task 0's list, the key, `PrepareStats`); every module is
  private. Hooks for the bench and the GPU test are `#[doc(hidden)]`.
- `block_on`, the waker and device setup exist once. With no adapter the GPU tests and the GPU bench fail; neither
  prints and returns.
- `build_row` has a CPU-only bench over a mixed row (the cells of `mixed_row` in `grid.rs`) on the bundled font.

**Tests:** `the_preview_key_equals_no_terminal_key`; `every_cursor_style_maps_to_a_shape` (extends
`configured_styles_map_to_their_shapes`). Adversarial: the terminal with the largest id; a preview of a terminal the
window also shows in a pane. The bench is checked with `cargo bench -p jetty-render --bench build_row -- --test`.

**Interfaces:** the key type's name (plans 17 and 18 use it) and the bench name `build_row` (plan 19 uses it).

- [ ] Write the tests. Run `cargo test -p jetty-render the_preview_key`. Expect a compile error.
- [ ] Implement in `jetty-render`, then follow the compiler through `jetty-ui`.
- [ ] Run `cargo test -p jetty-render`, `cargo test -p jetty-ui`, the bench check and the GPU tests. Record counts.
- [ ] Commit: `refactor(jetty-render,jetty-ui): a render-owned key and a seven-item public surface` with
  `Refs #223` and `Refs #226`.

## Task 11: The client's arguments and exit code

**Issue:** #226 (`apps/client`). **Files:** Modify and test `apps/client/src/main.rs` (`parse_args`, `main`, and
the closure that saves the screenshot).

**Requirement:** `parse_args` never exits the process: `--help` is a result `main` prints. `--cwd-from` with
`--overview` is an error, in either order. A `--screenshot` run exits non-zero when saving failed and when the
window closed before a screenshot was taken.

**Tests** (state from the `parse` helper): `help_is_a_result_not_an_exit` (today this would end the test process
with status 0); a case in `overview_excludes_attach_options` for `--cwd-from`; `a_failed_screenshot_is_a_failure`
(saving into a directory that does not exist, through the same closure `main` builds). Adversarial: `-h` after a
bad argument; `--help` with other options; a screenshot that was saved; no `--screenshot` at all.

- [ ] Write the tests. Run `cargo test -p jetty help_is_a_result` (find the package name in
  `apps/client/Cargo.toml`). Expect the test binary to stop early, or a compile error.
- [ ] Implement. Run the package's tests. Record counts.
- [ ] Commit: `fix(jetty-client-app): --help returns, --overview refuses --cwd-from, a failed screenshot fails`
  with `Refs #226` (use the scope the package's earlier commits use).

## Task 12: What `font.family` unset selects, and the three open questions

**Issue:** #226 (`font.family`; questions). Decision 4. **Files:** Modify `crates/jetty-config/src/settings.rs` (the
`family` rustdoc), `crates/jetty-config/src/catalogue.rs` (the hint), `docs/user/settings.md`,
`crates/jetty-render/src/atlas.rs` (one test), `crates/jetty-ui/src/app.rs` (one log line).

**Requirement:** The three texts name the family the code asks for and what is used when it is not installed. Find
both out first: read `measure` and `fallback::resolve_primary`. The window logs its GPU adapter's name and type
once at start, at `info`.

**Tests:** `an_unset_family_asks_for_the_documented_font` in `atlas.rs` pins the family name the font system gives
for `Family::Monospace`, so a cosmic-text upgrade that changes it fails here. Run
`grep -rn "system monospace" crates docs` afterwards: no hit may remain, and any test that pinned the old hint moves.

- [ ] Write the test with the family the texts will name. Run it; change the texts; run `cargo test -p jetty-config
  -p jetty-render`. Record counts.
- [ ] File three follow-up issues with `gh issue create` and record their numbers: resolving the system's monospace
  through fontconfig (decision 4's cost); what a window does on device loss and on a wgpu validation error (first
  read what eframe does at the pinned version and put it in the issue); the power preference (state what
  egui-wgpu's default is at the pinned version and which environment variable overrides it).
- [ ] Commit: `docs(jetty-config,jetty-render): say which font an unset family selects` with `Refs #226`.

## Task 13: The same skip rule in three other test files

**Issue:** #223 (the pattern outside the renderer). Decision 2. **Files:** Modify test code only:
`crates/jetty-server/tests/shell_integration.rs` (`have_shell`), `crates/jetty-context/tests/git.rs` (three
reftable tests), `crates/jetty-ui/src/settings_dialog/open_config.rs` (`run` in its test module).

**Requirement:** A missing shell, a git older than 2.45 or a missing `/bin/sh` fails the test with a message naming
it. If an edit outside test code seems needed, stop and record a ruling.

- [ ] Show each failing once: ask the helper for a shell named `no-such-shell-7f3a`, raise the git bound to
  `(99, 0)`, point `SH` at a missing path; see the failure; revert the probe.
- [ ] Run `cargo test -p jetty-server --test shell_integration`, `cargo test -p jetty-context --test git`,
  `cargo test -p jetty-ui open_config`. Record counts.
- [ ] Commit: `test(jetty-server,jetty-context,jetty-ui): a missing shell or git fails the test` with `Fixes #223`.

## Task 14: Closing

- [ ] Rebase onto `main` with rerere off and a backup tag on the branch first. Re-read every file both sides
  changed: `crates/jetty-ui/src/app/view.rs`, `overview.rs`, `term_view.rs`, `apps/client/src/main.rs`,
  `docs/engineering/standards.md`.
- [ ] Rebuild and run `scripts/check.sh`. Record passed, failed and ignored counts, and the ignored tests by name.
- [ ] Run the GPU tests once more, or list them as owner-run.
- [ ] Add `Fixes #226` to the last commit that refers to it. This branch closes #222, #223 and #226.
- [ ] Report: the ledger; the follow-up issue numbers from Task 12 and one for render-owned cell types; the
  owner-run checks. Those are: a sandboxed window showing `printf 'שלום עולם\n'` and an inverse blank cell under the
  cursor; `--screenshot` into a missing directory exits non-zero; on a hybrid laptop, the adapter the log names.
- [ ] Do not land. After the owner lands, close each issue by hand:
  `gh issue close <n> --comment "landed in <sha>"` (a `Fixes` line closes nothing until `main` is pushed).
