//! The client's copy of one terminal's screen, updated in place from
//! [`TermUpdate`]s, plus the pure helpers that map selections and pane sizes
//! onto it (tested).

use std::collections::HashMap;

use jetty_protocol::{DecodedCell, Modes, Style, TermUpdate, TerminalId, decode_row};
use jetty_render::grid::{GridView, SelRange};

use crate::selection::Selection;

/// One terminal as the client knows it.
#[derive(Debug, Default)]
pub struct TermView {
    /// The cells the renderer draws.
    pub grid: GridView,
    /// The terminal's input modes.
    pub modes: Modes,
    /// Lines scrolled back from the bottom (0 = live).
    pub display_offset: u32,
    /// Lines of scrollback available.
    pub history: u32,
    /// Decode buffer, reused so a row update allocates nothing.
    scratch: Vec<DecodedCell>,
    /// Rows a full update carried (reused).
    covered: Vec<bool>,
    /// The display offset the user's own `Scroll`/`ScrollToBottom` requests
    /// lead to, until an update reaches it (see [`selection_survives`]).
    scroll_target: Option<u32>,
}

/// Copies `src` into `dst`, reusing `dst`'s text buffer.
fn copy_cell(dst: &mut DecodedCell, src: &DecodedCell) {
    dst.text.clone_from(&src.text);
    dst.style = src.style;
    dst.wide_spacer = src.wide_spacer;
}

/// Makes `cell` a default blank, keeping its text buffer.
fn blank_cell(cell: &mut DecodedCell) {
    cell.text.clear();
    cell.style = Style::default();
    cell.wide_spacer = false;
}

impl TermView {
    /// Applies an update: a full update (or new dimensions) replaces the
    /// grid, changed rows are decoded into place and marked dirty.
    pub fn apply(&mut self, u: &TermUpdate) {
        let g = &mut self.grid;
        if (g.cols, g.rows) != (u.cols, u.rows) || !g.is_consistent() {
            // New size: fresh blank cells, every row dirty.
            g.resize(u.cols, u.rows);
        }
        // A same-size full update overwrites in place: the server reports
        // Full damage on every scroll, so this is the streaming-output path
        // and must not reallocate the cells.
        if u.full {
            self.covered.clear();
            self.covered.resize(usize::from(u.rows), false);
        }
        let cols = usize::from(u.cols);
        for row in &u.changed {
            if row.index >= u.rows {
                continue; // validate_server_msg rejects this; never index past the grid
            }
            decode_row(row, u.cols, &mut self.scratch);
            let start = usize::from(row.index) * cols;
            if let Some(dst) = g.cells.get_mut(start..start + cols) {
                for (d, s) in dst.iter_mut().zip(self.scratch.iter()) {
                    copy_cell(d, s);
                }
                g.dirty_rows.push(row.index);
                if let Some(c) = self.covered.get_mut(usize::from(row.index)) {
                    *c = true;
                }
            }
        }
        if u.full {
            // The protocol sends every row in a full update; blank any that
            // are missing rather than keep stale text.
            for (r, _) in self.covered.iter().enumerate().filter(|(_, c)| !**c) {
                let start = r * cols;
                if let Some(dst) = g.cells.get_mut(start..start + cols) {
                    dst.iter_mut().for_each(blank_cell);
                    g.dirty_rows.push(u16::try_from(r).unwrap_or(u16::MAX));
                }
            }
            self.covered.clear();
        }
        g.cursor = u.cursor;
        self.modes = u.modes;
        if self.scroll_target == Some(u.display_offset) || self.history != u.history {
            // Reached, or output moved the history under it: either way
            // later offset changes are not the user's.
            self.scroll_target = None;
        }
        self.display_offset = u.display_offset;
        self.history = u.history;
    }

    /// Records that the user asked to scroll by `delta` lines (positive is
    /// back into history; `None` returns to the live screen). The server
    /// applies requests in order and clamps to `0..=history`, so the offset
    /// they lead to is known here.
    pub fn user_scroll(&mut self, delta: Option<i32>) {
        let from = i64::from(self.scroll_target.unwrap_or(self.display_offset));
        let to = delta.map_or(0, |d| {
            (from + i64::from(d)).clamp(0, i64::from(self.history))
        });
        self.scroll_target = Some(u32::try_from(to).unwrap_or(0));
    }
}

/// Whether `sel` still names the text it was made on once update `u` is
/// applied to `v` (which still holds the state before `u`). Selection lines
/// are live-relative, so the text under them moves when output scrolls the
/// screen or history. The selection is lost when:
/// - the size changes (lines reflow);
/// - `history` changes (output pushed lines into it, or it was cleared);
/// - `display_offset` changes other than toward the user's own scroll
///   target (the server bumps it when output arrives while scrolled back);
/// - any changed row is one the selection covers.
///
/// The full resend that follows the user's own scroll moves no text, so it
/// keeps the selection. An empty selection (a click) always survives.
#[must_use]
pub fn selection_survives(sel: &Selection, v: &TermView, u: &TermUpdate) -> bool {
    if sel.is_empty() {
        return true;
    }
    if (u.cols, u.rows) != (v.grid.cols, v.grid.rows) || u.history != v.history {
        return false;
    }
    if u.display_offset != v.display_offset {
        let (from, to) = (v.display_offset, u.display_offset);
        return v
            .scroll_target
            .is_some_and(|t| (from.min(t)..=from.max(t)).contains(&to));
    }
    let ((first, _), (last, _)) = sel.range();
    let offset = i64::from(u.display_offset);
    !u.changed.iter().any(|r| {
        let line = i64::from(r.index) - offset;
        line >= i64::from(first) && line <= i64::from(last)
    })
}

/// The part of `sel` visible in a `cols` x `rows` viewport scrolled back by
/// `display_offset`, in viewport cells; `None` if nothing of it is visible
/// or it is empty.
#[must_use]
pub fn sel_range(sel: &Selection, display_offset: u32, cols: u16, rows: u16) -> Option<SelRange> {
    if sel.is_empty() || cols == 0 || rows == 0 {
        return None;
    }
    let ((l0, c0), (l1, c1)) = sel.range();
    let offset = i64::from(display_offset);
    let (r0, r1) = (i64::from(l0) + offset, i64::from(l1) + offset);
    let last_row = i64::from(rows) - 1;
    if r1 < 0 || r0 > last_row {
        return None;
    }
    let last_col = cols - 1;
    let start = if r0 < 0 {
        (0, 0)
    } else {
        (to_u16(r0), c0.min(last_col))
    };
    let end = if r1 > last_row {
        (rows - 1, last_col)
    } else {
        (to_u16(r1), c1.min(last_col))
    };
    Some(SelRange {
        start,
        end,
        block: false,
    })
}

/// A row already known to be within `0..rows`.
fn to_u16(v: i64) -> u16 {
    u16::try_from(v).unwrap_or(u16::MAX)
}

/// How much to grow (or shrink, if negative) a pane's grid area, in
/// physical pixels, so it holds exactly `target` cells (`cols`, `rows`) of
/// `cell_px`; `None` if it already does. Aims at the middle of the last cell
/// so pixel snapping cannot tip the count either way.
#[must_use]
pub fn grid_fit_delta(
    target: (u16, u16),
    grid_px: (f32, f32),
    cell_px: (f32, f32),
) -> Option<(f32, f32)> {
    let area = jetty_core::Rect {
        x: 0.0,
        y: 0.0,
        w: grid_px.0,
        h: grid_px.1,
    };
    if jetty_core::grid_dims(area, cell_px.0, cell_px.1) == target {
        return None;
    }
    let want = |n: u16, cell: f32| (f32::from(n) + 0.5) * cell;
    Some((
        want(target.0, cell_px.0) - grid_px.0,
        want(target.1, cell_px.1) - grid_px.1,
    ))
}

/// Remembers the size last sent for each terminal, so a resize goes out
/// only when a pane's grid size really changes (at most once per terminal
/// per frame, since each pane is measured once per frame).
#[derive(Debug, Default)]
pub struct ResizeTracker(HashMap<TerminalId, (u16, u16)>);

impl ResizeTracker {
    /// True if `dims` differs from what was last sent for `term`; records it.
    pub fn changed(&mut self, term: TerminalId, dims: (u16, u16)) -> bool {
        self.0.insert(term, dims) != Some(dims)
    }

    /// Forgets terminals not in `keep`.
    pub fn retain(&mut self, keep: impl Fn(TerminalId) -> bool) {
        self.0.retain(|t, _| keep(*t));
    }

    /// Forgets everything (after reconnecting).
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selection::SelKind;
    use jetty_protocol::{EncodedRow, Run};

    fn row(index: u16, text: &str) -> EncodedRow {
        let mut run = Run::default();
        run.text = text.into();
        let mut r = EncodedRow::default();
        r.index = index;
        r.runs = vec![run];
        r
    }

    fn update(cols: u16, rows: u16, full: bool, changed: Vec<EncodedRow>) -> TermUpdate {
        let mut u = TermUpdate::default();
        u.term = TerminalId::from(1);
        u.cols = cols;
        u.rows = rows;
        u.full = full;
        u.changed = changed;
        u
    }

    fn text(v: &TermView, r: u16) -> String {
        let s: String = v.grid.row(r).iter().map(|c| c.text.as_str()).collect();
        s.trim_end().to_owned()
    }

    #[test]
    fn full_update_sizes_the_grid_and_fills_it() {
        let mut v = TermView::default();
        let mut u = update(4, 2, true, vec![row(0, "ab"), row(1, "cd")]);
        u.cursor.row = 1;
        u.cursor.col = 2;
        u.cursor.visible = true;
        u.display_offset = 3;
        u.history = 10;
        u.modes.bracketed_paste = true;
        v.apply(&u);
        assert_eq!((v.grid.cols, v.grid.rows), (4, 2));
        assert!(v.grid.is_consistent());
        assert_eq!(text(&v, 0), "ab");
        assert_eq!(text(&v, 1), "cd");
        assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (1, 2));
        assert_eq!((v.display_offset, v.history), (3, 10));
        assert!(v.modes.bracketed_paste);
        let mut dirty = v.grid.dirty_rows.clone();
        dirty.sort_unstable();
        dirty.dedup();
        assert_eq!(dirty, vec![0, 1]);
    }

    #[test]
    fn partial_update_rewrites_only_changed_rows() {
        let mut v = TermView::default();
        v.apply(&update(3, 3, true, vec![row(0, "aaa"), row(1, "bbb")]));
        v.grid.dirty_rows.clear();
        v.apply(&update(3, 3, false, vec![row(1, "x")]));
        assert_eq!(text(&v, 0), "aaa");
        assert_eq!(text(&v, 1), "x");
        assert_eq!(v.grid.dirty_rows, vec![1]);
        assert!(v.grid.is_consistent());
    }

    /// Each non-empty cell's text buffer address.
    fn buffers(v: &TermView) -> Vec<*const u8> {
        v.grid
            .cells
            .iter()
            .filter(|c| c.text.capacity() > 0)
            .map(|c| c.text.as_ptr())
            .collect()
    }

    #[test]
    fn same_size_full_update_reuses_cell_buffers() {
        // Alacritty reports Full damage on every scroll, so this is the
        // streaming-output path: it must not reallocate per cell.
        let mut v = TermView::default();
        v.apply(&update(3, 2, true, vec![row(0, "abc"), row(1, "def")]));
        v.apply(&update(3, 2, true, vec![row(0, "ghi"), row(1, "jkl")]));
        let before = buffers(&v);
        assert_eq!(before.len(), 6);
        v.grid.dirty_rows.clear();
        v.apply(&update(3, 2, true, vec![row(0, "xyz"), row(1, "uvw")]));
        assert_eq!(buffers(&v), before, "cell buffers were reallocated");
        assert_eq!(text(&v, 0), "xyz");
        assert_eq!(text(&v, 1), "uvw");
        let mut dirty = v.grid.dirty_rows.clone();
        dirty.sort_unstable();
        assert_eq!(dirty, vec![0, 1]);
    }

    #[test]
    fn full_update_blanks_rows_it_does_not_carry() {
        let mut v = TermView::default();
        v.apply(&update(3, 2, true, vec![row(0, "abc"), row(1, "def")]));
        v.grid.dirty_rows.clear();
        v.apply(&update(3, 2, true, vec![row(0, "x")]));
        assert_eq!(text(&v, 0), "x");
        assert_eq!(text(&v, 1), "", "row 1 was not in the full update");
        let mut dirty = v.grid.dirty_rows.clone();
        dirty.sort_unstable();
        dirty.dedup();
        assert_eq!(dirty, vec![0, 1]);
    }

    #[test]
    fn new_dimensions_replace_the_grid_even_without_full() {
        let mut v = TermView::default();
        v.apply(&update(3, 2, true, vec![row(0, "abc")]));
        v.apply(&update(5, 4, false, vec![row(3, "z")]));
        assert_eq!((v.grid.cols, v.grid.rows), (5, 4));
        assert!(v.grid.is_consistent());
        assert_eq!(text(&v, 0), "");
        assert_eq!(text(&v, 3), "z");
    }

    fn sel(anchor: (i32, u16), head: (i32, u16), kind: SelKind) -> Selection {
        Selection {
            term: TerminalId::from(1),
            anchor,
            head,
            kind,
        }
    }

    #[test]
    fn selection_maps_to_viewport_rows() {
        let s = sel((1, 2), (2, 5), SelKind::Cell);
        let got = sel_range(&s, 0, 10, 5).unwrap();
        assert_eq!((got.start, got.end, got.block), ((1, 2), (2, 5), false));
        // Scrolled back 2 lines: the same text sits 2 rows lower.
        let got = sel_range(&s, 2, 10, 5).unwrap();
        assert_eq!((got.start, got.end), ((3, 2), (4, 5)));
    }

    #[test]
    fn selection_is_clipped_to_the_viewport() {
        // Starts in history, ends below the screen.
        let s = sel((-3, 4), (9, 1), SelKind::Cell);
        let got = sel_range(&s, 0, 10, 5).unwrap();
        assert_eq!((got.start, got.end), ((0, 0), (4, 9)));
        // Line selections end at the last column.
        let s = sel((1, 4), (1, 4), SelKind::Line);
        let got = sel_range(&s, 0, 10, 5).unwrap();
        assert_eq!((got.start, got.end), ((1, 0), (1, 9)));
        // Entirely in history, or empty: nothing to draw.
        assert!(sel_range(&sel((-5, 0), (-4, 3), SelKind::Cell), 0, 10, 5).is_none());
        assert!(sel_range(&sel((1, 1), (1, 1), SelKind::Cell), 0, 10, 5).is_none());
    }

    /// A view of `rows` rows at `display_offset` with `history` lines.
    fn view_at(rows: u16, display_offset: u32, history: u32) -> TermView {
        let mut v = TermView::default();
        let mut u = update(10, rows, true, Vec::new());
        u.display_offset = display_offset;
        u.history = history;
        v.apply(&u);
        v
    }

    /// An update of a 10 x `rows` terminal changing `changed` rows.
    fn moved(
        rows: u16,
        display_offset: u32,
        history: u32,
        full: bool,
        changed: &[u16],
    ) -> TermUpdate {
        let mut u = update(
            10,
            rows,
            full,
            changed.iter().map(|&r| row(r, "x")).collect(),
        );
        u.display_offset = display_offset;
        u.history = history;
        u
    }

    #[test]
    fn output_that_scrolls_the_screen_clears_the_selection() {
        // At the bottom, a new line pushes the text up: the same live lines
        // now hold different text.
        let v = view_at(5, 0, 20);
        let s = sel((1, 0), (2, 4), SelKind::Cell);
        let all = [0, 1, 2, 3, 4];
        assert!(!selection_survives(&s, &v, &moved(5, 0, 21, true, &all)));
    }

    #[test]
    fn changed_rows_clear_only_a_selection_they_cover() {
        let v = view_at(5, 0, 20);
        let s = sel((1, 0), (2, 4), SelKind::Cell);
        assert!(selection_survives(&s, &v, &moved(5, 0, 20, false, &[4])));
        assert!(!selection_survives(&s, &v, &moved(5, 0, 20, false, &[2])));
        // Scrolled back 3: viewport row 4 is live line 1.
        let v = view_at(5, 3, 20);
        assert!(!selection_survives(&s, &v, &moved(5, 3, 20, false, &[4])));
        assert!(selection_survives(&s, &v, &moved(5, 3, 20, false, &[0])));
    }

    #[test]
    fn offset_or_history_changes_from_output_clear_the_selection() {
        let s = sel((-4, 0), (-3, 4), SelKind::Cell);
        // Scrolled back while output arrives: the server bumps the offset.
        let v = view_at(5, 3, 20);
        assert!(!selection_survives(
            &s,
            &v,
            &moved(5, 4, 21, true, &[0, 1, 2, 3, 4])
        ));
        // An offset change nobody asked for.
        assert!(!selection_survives(
            &s,
            &v,
            &moved(5, 5, 20, true, &[0, 1, 2, 3, 4])
        ));
        // History shrinking (the program cleared the scrollback).
        assert!(!selection_survives(
            &s,
            &v,
            &moved(5, 0, 0, true, &[0, 1, 2, 3, 4])
        ));
        // A resize reflows the lines.
        let mut u = moved(5, 3, 20, false, &[]);
        u.cols = 12;
        assert!(!selection_survives(&s, &v, &u));
    }

    #[test]
    fn the_users_own_scroll_keeps_the_selection() {
        let s = sel((-4, 0), (-3, 4), SelKind::Cell);
        let all = [0, 1, 2, 3, 4];
        let mut v = view_at(5, 0, 20);
        v.user_scroll(Some(3));
        v.user_scroll(Some(3));
        // The full resend after the scroll moves no text, also at an
        // intermediate offset while both scrolls are in flight.
        assert!(selection_survives(&s, &v, &moved(5, 3, 20, true, &all)));
        v.apply(&moved(5, 3, 20, true, &all));
        assert!(selection_survives(&s, &v, &moved(5, 6, 20, true, &all)));
        v.apply(&moved(5, 6, 20, true, &all));
        // Reached: a later offset change is not the user's.
        assert!(!selection_survives(&s, &v, &moved(5, 7, 20, true, &all)));
        // Back to the bottom.
        v.user_scroll(None);
        assert!(selection_survives(&s, &v, &moved(5, 0, 20, true, &all)));
    }

    #[test]
    fn user_scroll_target_is_clamped_to_history() {
        let mut v = view_at(5, 0, 4);
        v.user_scroll(Some(100));
        assert_eq!(v.scroll_target, Some(4));
        v.user_scroll(Some(-100));
        assert_eq!(v.scroll_target, Some(0));
        v.user_scroll(None);
        assert_eq!(v.scroll_target, Some(0));
        v.apply(&moved(5, 0, 4, false, &[]));
        assert_eq!(v.scroll_target, None, "reached");
    }

    #[test]
    fn grid_fit_asks_for_the_middle_of_the_target_cell_count() {
        let cell = (9.0, 20.0);
        // 103 x 28 cells is 927 x 560 px; anything within the last cell fits.
        assert_eq!(grid_fit_delta((103, 28), (927.0, 560.0), cell), None);
        assert_eq!(grid_fit_delta((103, 28), (935.9, 579.9), cell), None);
        // Too big or too small: aim for 103.5 x 28.5 cells.
        let (dx, dy) = grid_fit_delta((103, 28), (1000.0, 600.0), cell).unwrap();
        assert!((dx - (931.5 - 1000.0)).abs() < 1e-3, "{dx}");
        assert!((dy - (570.0 - 600.0)).abs() < 1e-3, "{dy}");
        let (dx, dy) = grid_fit_delta((103, 28), (900.0, 500.0), cell).unwrap();
        assert!((dx - 31.5).abs() < 1e-3 && (dy - 70.0).abs() < 1e-3);
    }

    #[test]
    fn resize_is_sent_once_per_change() {
        let mut r = ResizeTracker::default();
        let t = TerminalId::from(1);
        assert!(r.changed(t, (80, 24)));
        assert!(!r.changed(t, (80, 24)));
        assert!(r.changed(t, (100, 24)));
        assert!(r.changed(TerminalId::from(2), (100, 24)));
        r.retain(|x| x == TerminalId::from(2));
        assert!(r.changed(t, (100, 24)), "forgotten terminal resends");
    }
}
