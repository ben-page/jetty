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
    /// The terminal's epoch: absolute lines are comparable within one.
    pub epoch: u32,
    /// Lines scrolled off the top of the live screen since the epoch began.
    pub scrolled: u64,
    /// Decode buffer, reused so a row update allocates nothing.
    scratch: Vec<DecodedCell>,
    /// Rows a full update carried (reused).
    covered: Vec<bool>,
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
        self.display_offset = u.display_offset;
        self.history = u.history;
        self.epoch = u.epoch;
        self.scrolled = u.scrolled;
    }

    /// The absolute line of the top viewport row.
    #[must_use]
    pub fn top_line(&self) -> u64 {
        self.scrolled.saturating_sub(u64::from(self.display_offset))
    }

    /// Whether `sel` still names the text it was made on once update `u` is
    /// applied (`self` still holds the state before `u`). Absolute lines
    /// survive output that scrolls the screen, so a non-empty selection is
    /// lost only when:
    /// 1. the epoch or the column count changed;
    /// 2. its first line has rotated out of the scrollback;
    /// 3. a changed row of `u` covers a selected line on the live screen
    ///    that was visible before, and the row's text differs from the old
    ///    text at that absolute line (rows below a scroll margin can be
    ///    renumbered without an epoch change). History lines are immutable,
    ///    so they are never compared; a line not visible before cannot be
    ///    compared and is kept.
    ///
    /// An empty selection (a click) survives unless the epoch or columns changed. A method because it
    /// reuses the decode buffer.
    #[must_use]
    pub fn selection_survives(&mut self, sel: &Selection, u: &TermUpdate) -> bool {
        // Before the empty check: a click that outlives an epoch change
        // must not become a drag carrying the old epoch.
        if u.epoch != sel.epoch || u.cols != self.grid.cols {
            return false;
        }
        if sel.is_empty() {
            return true;
        }
        let ((first, _), (last, _)) = sel.range();
        if first < u.scrolled.saturating_sub(u64::from(u.history)) {
            return false;
        }
        let old_top = self.top_line();
        let new_top = u.scrolled.saturating_sub(u64::from(u.display_offset));
        let cols = usize::from(self.grid.cols);
        for r in &u.changed {
            if r.index >= u.rows {
                continue;
            }
            let line = new_top + u64::from(r.index);
            // Only live-screen lines can change in place, and only lines
            // that were visible before can be compared.
            if line < u.scrolled || line < first || line > last || line < old_top {
                continue;
            }
            let Ok(old_row) = u16::try_from(line - old_top) else {
                continue;
            };
            if old_row >= self.grid.rows || !self.grid.is_consistent() {
                continue;
            }
            decode_row(r, u.cols, &mut self.scratch);
            let start = usize::from(old_row) * cols;
            let Some(old) = self.grid.cells.get(start..start + cols) else {
                continue;
            };
            let same = self.scratch.len() == old.len()
                && self.scratch.iter().zip(old).all(|(n, o)| n.text == o.text);
            if !same {
                return false;
            }
        }
        true
    }
}

/// The part of `sel` visible in a `cols` x `rows` viewport whose top row is
/// absolute line `top_line`, in viewport cells; `None` if nothing of it is
/// visible or it is empty.
#[must_use]
pub fn sel_range(sel: &Selection, top_line: u64, cols: u16, rows: u16) -> Option<SelRange> {
    if sel.is_empty() || cols == 0 || rows == 0 {
        return None;
    }
    let ((l0, c0), (l1, c1)) = sel.range();
    let last_row = u64::from(rows) - 1;
    if l1 < top_line || l0 > top_line + last_row {
        return None;
    }
    let last_col = cols - 1;
    let start = if l0 < top_line {
        (0, 0)
    } else {
        (to_u16(l0 - top_line), c0.min(last_col))
    };
    let end = if l1 - top_line > last_row {
        (rows - 1, last_col)
    } else {
        (to_u16(l1 - top_line), c1.min(last_col))
    };
    Some(SelRange {
        start,
        end,
        block: false,
    })
}

/// A row already known to be within `0..rows`.
fn to_u16(v: u64) -> u16 {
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

    fn sel(anchor: (u64, u16), head: (u64, u16), kind: SelKind) -> Selection {
        Selection {
            term: TerminalId::from(1),
            epoch: 0,
            anchor,
            head,
            kind,
        }
    }

    #[test]
    fn sel_range_maps_absolute_lines_to_viewport_rows() {
        let s = sel((101, 2), (102, 5), SelKind::Cell);
        let got = sel_range(&s, 100, 10, 5).unwrap();
        assert_eq!((got.start, got.end, got.block), ((1, 2), (2, 5), false));
        // Scrolled back 2 lines: the top row is line 98.
        let got = sel_range(&s, 98, 10, 5).unwrap();
        assert_eq!((got.start, got.end), ((3, 2), (4, 5)));
        // Starts above the viewport, ends below it.
        let s = sel((97, 4), (109, 1), SelKind::Cell);
        let got = sel_range(&s, 100, 10, 5).unwrap();
        assert_eq!((got.start, got.end), ((0, 0), (4, 9)));
        // Line selections end at the last column.
        let s = sel((101, 4), (101, 4), SelKind::Line);
        let got = sel_range(&s, 100, 10, 5).unwrap();
        assert_eq!((got.start, got.end), ((1, 0), (1, 9)));
        // Entirely above or below the viewport, or empty: nothing to draw.
        assert!(sel_range(&sel((90, 0), (91, 3), SelKind::Cell), 100, 10, 5).is_none());
        assert!(sel_range(&sel((105, 0), (106, 3), SelKind::Cell), 100, 10, 5).is_none());
        assert!(sel_range(&sel((101, 1), (101, 1), SelKind::Cell), 100, 10, 5).is_none());
    }

    #[test]
    fn top_line_is_scrolled_minus_display_offset() {
        let mut v = TermView {
            scrolled: 10,
            display_offset: 3,
            ..TermView::default()
        };
        assert_eq!(v.top_line(), 7);
        v.display_offset = 30;
        assert_eq!(v.top_line(), 0, "saturates");
    }

    /// A view of `rows` rows, the given rows holding `texts`, at `scrolled`.
    fn view_with(rows: u16, scrolled: u64, history: u32, texts: &[&str]) -> TermView {
        let mut v = TermView::default();
        let changed = texts
            .iter()
            .enumerate()
            .map(|(i, t)| row(u16::try_from(i).unwrap(), t))
            .collect();
        let mut u = update(10, rows, true, changed);
        u.scrolled = scrolled;
        u.history = history;
        v.apply(&u);
        v
    }

    /// An update of a 10 x `rows` terminal at `scrolled` changing the given
    /// `(row, text)` pairs.
    fn next(rows: u16, scrolled: u64, history: u32, changed: &[(u16, &str)]) -> TermUpdate {
        let mut u = update(
            10,
            rows,
            false,
            changed.iter().map(|&(r, t)| row(r, t)).collect(),
        );
        u.scrolled = scrolled;
        u.history = history;
        u
    }

    #[test]
    fn history_selection_survives_streaming_output() {
        // History is full (20): each update scrolls one line out of the top,
        // so the oldest held line (scrolled - 20) climbs from 81 to 85. The
        // selection on lines 85..=86 survives until line 85 itself rotates out.
        let mut v = view_with(5, 100, 20, &["a", "b", "c", "d", "e"]);
        let s = sel((85, 0), (86, 4), SelKind::Cell);
        for i in 1..=6u64 {
            let rows: Vec<(u16, &str)> = (0..5).map(|r| (r, "new")).collect();
            let mut u = next(5, 100 + i, 20, &rows);
            u.full = true;
            // Oldest held line is 80 + i: held through 85, gone at 86.
            assert_eq!(v.selection_survives(&s, &u), i <= 5, "update {i}");
            v.apply(&u);
        }
    }

    #[test]
    fn click_does_not_survive_an_epoch_change() {
        let mut v = view_with(5, 100, 20, &[]);
        let click = sel((101, 3), (101, 3), SelKind::Cell);
        assert!(v.selection_survives(&click, &next(5, 100, 20, &[])));
        let mut u = next(5, 100, 20, &[]);
        u.epoch = 1;
        assert!(!v.selection_survives(&click, &u));
    }

    #[test]
    fn live_line_is_compared_while_scrolled_back() {
        // scrolled 100, display_offset 2: viewport row r is line 98 + r, so
        // live line 101 is old row 3.
        let mut u = update(
            10,
            5,
            true,
            ["a", "b", "c", "d", "e"]
                .iter()
                .enumerate()
                .map(|(i, t)| row(u16::try_from(i).unwrap(), t))
                .collect(),
        );
        u.scrolled = 100;
        u.display_offset = 2;
        u.history = 20;
        let mut v = TermView::default();
        v.apply(&u);
        let s = sel((101, 0), (101, 4), SelKind::Cell);
        let mut changed = next(5, 100, 20, &[(3, "zzz")]);
        changed.display_offset = 2;
        assert!(!v.selection_survives(&s, &changed));
        let mut same = next(5, 100, 20, &[(3, "d")]);
        same.display_offset = 2;
        assert!(v.selection_survives(&s, &same));
    }

    #[test]
    fn selection_rotated_out_of_history_is_dropped() {
        let mut v = view_with(5, 22, 20, &["a", "b", "c", "d", "e"]);
        let s = sel((2, 0), (3, 4), SelKind::Cell);
        // Oldest held line is 22 - 20 = 2: still there.
        assert!(v.selection_survives(&s, &next(5, 22, 20, &[])));
        // Oldest held line is 3: line 2 has rotated out.
        assert!(!v.selection_survives(&s, &next(5, 23, 20, &[])));
    }

    #[test]
    fn selection_dies_with_its_epoch() {
        let mut v = view_with(5, 100, 20, &[]);
        let s = sel((90, 0), (91, 4), SelKind::Cell);
        assert!(v.selection_survives(&s, &next(5, 100, 20, &[])));
        let mut u = next(5, 100, 20, &[]);
        u.epoch = 1;
        assert!(!v.selection_survives(&s, &u));
        let mut u = next(5, 100, 20, &[]);
        u.cols = 12;
        assert!(!v.selection_survives(&s, &u));
    }

    #[test]
    fn live_line_rewritten_in_place_drops_the_selection() {
        let mut v = view_with(5, 100, 20, &["a", "b", "c", "d", "e"]);
        // Live line 101 is viewport row 1.
        let s = sel((101, 0), (102, 4), SelKind::Cell);
        assert!(!v.selection_survives(&s, &next(5, 100, 20, &[(1, "zzz")])));
        // The same text again is not a change.
        assert!(v.selection_survives(&s, &next(5, 100, 20, &[(1, "b")])));
        // A changed row outside the selection is fine.
        assert!(v.selection_survives(&s, &next(5, 100, 20, &[(4, "zzz")])));
    }

    #[test]
    fn live_line_moved_up_unchanged_keeps_the_selection() {
        let mut v = view_with(5, 100, 20, &["a", "b", "c", "d", "e"]);
        // Line 102 holds "c". After one scroll it sits at row 1 of the new
        // screen (scrolled 101), and the update carries every row.
        let s = sel((102, 0), (102, 4), SelKind::Cell);
        let rows = [(0, "b"), (1, "c"), (2, "d"), (3, "e"), (4, "f")];
        let mut u = next(5, 101, 21, &rows);
        u.full = true;
        assert!(v.selection_survives(&s, &u));
        // Had line 102 changed instead, it would be dropped.
        let rows = [(0, "b"), (1, "q"), (2, "d"), (3, "e"), (4, "f")];
        let mut u = next(5, 101, 21, &rows);
        u.full = true;
        assert!(!v.selection_survives(&s, &u));
    }

    #[test]
    fn user_scroll_keeps_the_selection() {
        let mut v = view_with(5, 100, 20, &["a", "b", "c", "d", "e"]);
        let s = sel((95, 0), (96, 4), SelKind::Cell);
        let rows: Vec<(u16, &str)> = (0..5).map(|r| (r, "h")).collect();
        let mut u = next(5, 100, 20, &rows);
        u.full = true;
        u.display_offset = 6;
        assert!(v.selection_survives(&s, &u));
        v.apply(&u);
        assert_eq!(v.top_line(), 94);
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
