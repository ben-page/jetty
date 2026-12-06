//! The client's copy of one terminal's screen, updated in place from
//! [`TermUpdate`]s, plus the pure helpers that map selections and pane sizes
//! onto it (tested).

use std::collections::HashMap;

use jetty_protocol::{DecodedCell, Modes, TermUpdate, TerminalId, decode_row};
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
}

impl TermView {
    /// Applies an update: a full update (or new dimensions) replaces the
    /// grid, changed rows are decoded into place and marked dirty.
    pub fn apply(&mut self, u: &TermUpdate) {
        let g = &mut self.grid;
        if u.full || (g.cols, g.rows) != (u.cols, u.rows) || !g.is_consistent() {
            // Marks every row dirty.
            g.resize(u.cols, u.rows);
        }
        let cols = usize::from(u.cols);
        for row in &u.changed {
            if row.index >= u.rows {
                continue; // validate_server_msg rejects this; never index past the grid
            }
            decode_row(row, u.cols, &mut self.scratch);
            let start = usize::from(row.index) * cols;
            if let Some(dst) = g.cells.get_mut(start..start + cols) {
                // Swapping keeps both rows' `String` buffers for reuse.
                for (d, s) in dst.iter_mut().zip(self.scratch.iter_mut()) {
                    std::mem::swap(d, s);
                }
                g.dirty_rows.push(row.index);
            }
        }
        g.cursor = u.cursor;
        self.modes = u.modes;
        self.display_offset = u.display_offset;
        self.history = u.history;
    }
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
