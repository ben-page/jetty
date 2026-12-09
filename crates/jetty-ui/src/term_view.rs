//! The client's copy of one terminal's screen, updated in place from
//! [`TermUpdate`]s, plus the pure helpers that map selections and pane sizes
//! onto it (tested). An input method's preedit is drawn into the grid as an
//! overlay (`overlay`).

mod overlay;

use std::collections::HashMap;

use jetty_protocol::{
    CursorView, DecodedCell, Modes, Pos, PosRange, Style, TermUpdate, TerminalId, decode_row,
};
use jetty_render::grid::{GridView, SelRange};

use crate::ime::PreeditCell;
use crate::selection::Selection;
use overlay::Overlay;

/// One terminal as the client knows it.
#[derive(Debug, Default)]
pub struct TermView {
    /// The cells the renderer draws.
    pub grid: GridView,
    /// The program's cursor, as the latest update showed it. The grid's
    /// cursor is this one except while select mode draws its own there or a
    /// preedit is drawn (then it is the input method's caret).
    pub program_cursor: CursorView,
    /// The terminal's input modes.
    pub modes: Modes,
    /// Lines scrolled back from the bottom (0 = live).
    pub display_offset: u32,
    /// Lines of scrollback available.
    pub history: u32,
    /// The position of every viewport row's first cell.
    pub row_starts: Vec<Pos>,
    /// The oldest position the terminal's screen still holds.
    pub oldest: Pos,
    /// The last row start of the latest update shown at the live bottom
    /// (`display_offset == 0`), at its last cell (`offset: u32::MAX`, which
    /// the server clamps to the row's end): the newest text this client has
    /// seen, where a backward search wraps from. `None` until such an update.
    pub live_bottom: Option<Pos>,
    /// Decode buffer, reused so a row update allocates nothing.
    scratch: Vec<DecodedCell>,
    /// Rows a full update carried (reused).
    covered: Vec<bool>,
    /// The input method's preedit, drawn over the cursor row.
    overlay: Overlay,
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

/// Marks the rows the overlay was lifted from and drawn on dirty, each once.
fn mark_overlay_rows(g: &mut GridView, lifted: Option<u16>, drawn: Option<u16>) {
    g.dirty_rows.extend(lifted);
    g.dirty_rows.extend(drawn.filter(|d| Some(*d) != lifted));
}

impl TermView {
    /// Applies an update: a full update (or new dimensions) replaces the
    /// grid, changed rows are decoded into place and marked dirty. A preedit
    /// overlay is lifted off first and drawn again at the new cursor after;
    /// new dimensions drop it.
    pub fn apply(&mut self, u: &TermUpdate) {
        let g = &mut self.grid;
        let lifted = if (g.cols, g.rows) != (u.cols, u.rows) || !g.is_consistent() {
            // New size: fresh blank cells, every row dirty. The saved cells
            // belong to the old grid and the layout to the old width.
            self.overlay.discard();
            g.resize(u.cols, u.rows);
            None
        } else {
            self.overlay.lift(g, self.program_cursor)
        };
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
        self.program_cursor = u.cursor;
        self.modes = u.modes;
        self.display_offset = u.display_offset;
        self.history = u.history;
        self.row_starts.clone_from(&u.row_starts);
        self.oldest = u.oldest;
        if u.display_offset == 0
            && let Some(last) = u.row_starts.last()
        {
            self.live_bottom = Some(Pos::new(last.screen, last.line, u32::MAX));
        }
        let drawn = self.overlay.draw(&mut self.grid, u.cursor);
        mark_overlay_rows(&mut self.grid, lifted, drawn);
    }

    /// Shows `cells` on the cursor row (saving what they cover), or removes
    /// the overlay (`None`). `caret` is the column [`crate::ime::layout`]
    /// returned with them.
    ///
    /// Lay the cells out at [`program_cursor`](Self::program_cursor)'s column:
    /// `grid.cursor` is the caret while a preedit shows. Only their columns
    /// relative to each other matter: the overlay starts at the real cursor,
    /// shifted left to end by the last column, and the grid's cursor moves to
    /// the caret. The overlay stays through updates (each one draws it again
    /// at the new cursor) until it is removed or the grid's size changes. It
    /// is display only: row starts and positions are untouched, and the
    /// selection and range checks read the cells it covers.
    pub fn set_preedit(&mut self, overlay: Option<(&[PreeditCell], u16)>) {
        let lifted = self.overlay.lift(&mut self.grid, self.program_cursor);
        let drawn = match overlay {
            Some((cells, caret)) if !cells.is_empty() => {
                self.overlay.set(cells, caret);
                self.overlay.draw(&mut self.grid, self.program_cursor)
            }
            _ => {
                self.overlay.discard();
                None
            }
        };
        mark_overlay_rows(&mut self.grid, lifted, drawn);
    }

    /// Whether a preedit overlay is set: drawn, or waiting for the cursor to
    /// be on screen. A new size (or an inconsistent grid) drops it.
    #[must_use]
    pub fn has_preedit(&self) -> bool {
        self.overlay.is_set()
    }

    /// Whether a preedit overlay is drawn, so `grid.cursor` is its caret
    /// (D10).
    #[must_use]
    pub fn preedit_drawn(&self) -> bool {
        self.overlay.is_drawn()
    }

    /// The position of the cell at viewport (`row`, `col`): its row's start
    /// plus the column. `None` outside the grid.
    #[must_use]
    pub fn pos_at(&self, row: u16, col: u16) -> Option<Pos> {
        pos_at(&self.row_starts, self.grid.cols, row, col)
    }

    /// Whether `sel` still names the text it was made on once update `u` is
    /// applied (`self` still holds the state before `u`): an empty selection
    /// (a click) survives anything on its screen; any other follows
    /// [`range_survives`](Self::range_survives).
    #[must_use]
    pub fn selection_survives(&mut self, sel: &Selection, u: &TermUpdate) -> bool {
        if sel.is_empty() {
            return u
                .row_starts
                .first()
                .is_none_or(|s| s.screen == sel.anchor.screen);
        }
        self.range_survives(sel.range(), u)
    }

    /// Whether `range` (a selection's span or a search match) still names the
    /// text it was found on once update `u` is applied (`self` still holds
    /// the state before `u`). Positions survive output that scrolls the
    /// screen and a resize that reflows it, so a range is lost only when:
    /// 1. the update is for another screen;
    /// 2. the text at its start has been evicted (`u.oldest`);
    /// 3. a changed live row that was on screen before, at the same start
    ///    position, overlaps it with different text (a program edited the
    ///    row in place). Skipped when the size changed: a reflowed row
    ///    cannot be compared cell by cell. History rows are immutable, so
    ///    they are never compared. Under a preedit overlay the real (saved)
    ///    cells are compared, never the preedit.
    ///
    /// A method because it reuses the decode buffer.
    #[must_use]
    pub fn range_survives(&mut self, range: PosRange, u: &TermUpdate) -> bool {
        if u.row_starts
            .first()
            .is_some_and(|s| s.screen != range.start.screen)
        {
            return false;
        }
        if range.start < u.oldest {
            return false;
        }
        if (u.cols, u.rows) != (self.grid.cols, self.grid.rows) || !self.grid.is_consistent() {
            return true;
        }
        let cols = usize::from(u.cols);
        for r in &u.changed {
            if r.index >= u.rows || u32::from(r.index) < u.display_offset {
                continue;
            }
            let Some(&start) = u.row_starts.get(usize::from(r.index)) else {
                continue;
            };
            let last = cell_pos(start, u.cols.saturating_sub(1));
            if last < range.start || start > range.end {
                continue;
            }
            let Some(old_row) = self.row_starts.iter().position(|s| *s == start) else {
                continue;
            };
            decode_row(r, u.cols, &mut self.scratch);
            let from = old_row * cols;
            let Some(old) = self.grid.cells.get(from..from + cols) else {
                continue;
            };
            // Under the preedit overlay, the real cells are the saved ones.
            let same =
                self.scratch.len() == old.len()
                    && self.scratch.iter().zip(old).enumerate().all(|(c, (n, o))| {
                        n.text == self.overlay.under(old_row, c).unwrap_or(o).text
                    });
            if !same {
                return false;
            }
        }
        true
    }
}

// Positions and viewport cells. A position names a cell as its logical line
// and the cells from that line's start; a viewport row names the position of
// its first cell. Going from a position to a cell is `cell_of` alone, so
// select mode's cursor, the selection and search highlights all show a
// position in the same cell.

/// The position of the cell `col` cells after the row start `start`.
#[must_use]
pub fn cell_pos(start: Pos, col: u16) -> Pos {
    Pos::new(
        start.screen,
        start.line,
        start.offset.saturating_add(u32::from(col)),
    )
}

/// The position of viewport cell (`row`, `col`) in a viewport `cols` wide
/// whose rows start at `row_starts`: its row's start plus the column.
/// `None` outside the viewport.
#[must_use]
pub fn pos_at(row_starts: &[Pos], cols: u16, row: u16, col: u16) -> Option<Pos> {
    if col >= cols {
        return None;
    }
    Some(cell_pos(*row_starts.get(usize::from(row))?, col))
}

/// The viewport cell (row, column) showing `pos`, in a viewport `cols` wide
/// whose rows start at `row_starts`; `None` when it is not on screen.
///
/// **Past the end.** A position past its line's last row (a resize
/// narrowed the line, or a line selection's end) shows at that row's last
/// cell, where the server's `locate` puts it, so a copy reads from the cell
/// shown. On the viewport's last row it is not shown: the line may go on
/// below.
#[must_use]
pub fn cell_of(pos: Pos, row_starts: &[Pos], cols: u16) -> Option<(u16, u16)> {
    if cols == 0 {
        return None;
    }
    let row = row_starts
        .iter()
        .rposition(|s| s.screen == pos.screen && s.line == pos.line && s.offset <= pos.offset)?;
    let into = pos.offset - row_starts.get(row)?.offset;
    let col = match u16::try_from(into) {
        Ok(c) if c < cols => c,
        _ if row + 1 < row_starts.len() => cols - 1,
        _ => return None,
    };
    Some((u16::try_from(row).ok()?, col))
}

/// The part of `range` visible in a viewport of `cols` columns whose rows
/// start at `row_starts`, in viewport cells; `None` if nothing of it is
/// visible. A one-cell range is one cell (unlike an empty selection). Each
/// end on screen is the cell [`cell_of`] shows it in; an end above the
/// viewport starts at its first overlapping row's first cell, one below ends
/// at its last overlapping row's last cell.
#[must_use]
pub fn range_cells(range: PosRange, row_starts: &[Pos], cols: u16) -> Option<SelRange> {
    if cols == 0 {
        return None;
    }
    let last_col = cols - 1;
    let overlaps = |start: &Pos| cell_pos(*start, last_col) >= range.start && *start <= range.end;
    let index = |row: usize| u16::try_from(row).ok();
    let start = match cell_of(range.start, row_starts, cols) {
        Some(cell) => cell,
        None => (index(row_starts.iter().position(overlaps)?)?, 0),
    };
    let end = match cell_of(range.end, row_starts, cols) {
        Some(cell) => cell,
        None => (index(row_starts.iter().rposition(overlaps)?)?, last_col),
    };
    Some(SelRange {
        start,
        end,
        block: false,
    })
}

/// The part of `sel` visible in a viewport of `cols` columns whose rows start
/// at `row_starts`, in viewport cells; `None` if nothing of it is visible or
/// it is empty.
#[must_use]
pub fn sel_range(sel: &Selection, row_starts: &[Pos], cols: u16) -> Option<SelRange> {
    if sel.is_empty() {
        return None;
    }
    range_cells(sel.range(), row_starts, cols)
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
    use jetty_protocol::{Color, EncodedRow, Run, ScreenView, flags};

    fn row(index: u16, text: &str) -> EncodedRow {
        let mut run = Run::default();
        run.text = text.into();
        let mut r = EncodedRow::default();
        r.index = index;
        r.runs = vec![run];
        r
    }

    /// A row of `narrow` text followed by `wide` text in a `WIDE` run.
    fn wide_row(index: u16, narrow: &str, wide: &str) -> EncodedRow {
        let mut r = row(index, narrow);
        let mut run = Run::default();
        run.text = wide.into();
        run.style.flags = flags::WIDE;
        r.runs.push(run);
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
        u.modes.alt_screen = true;
        v.apply(&u);
        assert_eq!((v.grid.cols, v.grid.rows), (4, 2));
        assert!(v.grid.is_consistent());
        assert_eq!(text(&v, 0), "ab");
        assert_eq!(text(&v, 1), "cd");
        assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (1, 2));
        assert_eq!((v.display_offset, v.history), (3, 10));
        assert!(v.modes.alt_screen);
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

    fn p(line: u64, offset: u32) -> Pos {
        Pos::new(ScreenView::Primary, line, offset)
    }

    fn sel(anchor: Pos, head: Pos, kind: SelKind) -> Selection {
        Selection {
            term: TerminalId::from(1),
            anchor,
            head,
            kind,
        }
    }

    fn starts() -> Vec<Pos> {
        vec![p(7, 0), p(7, 5), p(8, 0)]
    }

    /// A 5-column view of three rows holding `texts`, starting at `starts()`.
    fn view_with(texts: &[&str]) -> TermView {
        let changed = texts
            .iter()
            .enumerate()
            .map(|(i, t)| row(u16::try_from(i).unwrap(), t))
            .collect();
        let mut u = update(5, 3, true, changed);
        u.row_starts = starts();
        let mut v = TermView::default();
        v.apply(&u);
        v
    }

    /// An update of the view's shape changing the given `(row, text)` pairs.
    fn next(changed: &[(u16, &str)]) -> TermUpdate {
        let mut u = update(
            5,
            3,
            false,
            changed.iter().map(|&(r, t)| row(r, t)).collect(),
        );
        u.row_starts = starts();
        u
    }

    #[test]
    fn pos_at_adds_the_column_to_the_row_start() {
        let v = view_with(&["abcde", "fghij", "klmno"]);
        assert_eq!(v.pos_at(1, 2), Some(p(7, 7)));
        assert_eq!(v.pos_at(2, 0), Some(p(8, 0)));
    }

    #[test]
    fn pos_at_outside_the_grid_is_none() {
        let v = view_with(&["abcde", "fghij", "klmno"]);
        assert_eq!(v.pos_at(3, 0), None);
        assert_eq!(v.pos_at(0, 5), None);
    }

    #[test]
    fn sel_range_maps_positions_to_cells() {
        let s = sel(p(7, 3), p(7, 7), SelKind::Cell);
        let got = sel_range(&s, &starts(), 5).unwrap();
        assert_eq!((got.start, got.end, got.block), ((0, 3), (1, 2), false));
        // A line selection covers whole rows of its logical line.
        let s = sel(p(7, 3), p(7, 3), SelKind::Line);
        let got = sel_range(&s, &starts(), 5).unwrap();
        assert_eq!((got.start, got.end), ((0, 0), (1, 4)));
    }

    #[test]
    fn sel_range_clips_at_the_viewport() {
        let s = sel(p(2, 0), p(7, 1), SelKind::Cell);
        let got = sel_range(&s, &starts(), 5).unwrap();
        assert_eq!((got.start, got.end), ((0, 0), (0, 1)));
        let s = sel(p(8, 3), p(20, 0), SelKind::Cell);
        let got = sel_range(&s, &starts(), 5).unwrap();
        assert_eq!((got.start, got.end), ((2, 3), (2, 4)));
        assert!(sel_range(&sel(p(9, 0), p(9, 3), SelKind::Cell), &starts(), 5).is_none());
        assert!(sel_range(&sel(p(7, 1), p(7, 1), SelKind::Cell), &starts(), 5).is_none());
    }

    #[test]
    fn sel_range_of_another_screen_is_none() {
        let alt = |line, offset| Pos::new(ScreenView::Alternate, line, offset);
        let s = sel(alt(7, 0), alt(8, 2), SelKind::Cell);
        assert!(sel_range(&s, &starts(), 5).is_none());
    }

    #[test]
    fn selection_survives_output_that_scrolls() {
        let mut v = view_with(&["abcde", "fghij", "klmno"]);
        let s = sel(p(7, 6), p(8, 2), SelKind::Cell);
        // One line scrolled off: the rows now start one row later, text moved up.
        let mut u = next(&[(0, "fghij"), (1, "klmno"), (2, "pqrst")]);
        u.full = true;
        u.row_starts = vec![p(7, 5), p(8, 0), p(9, 0)];
        assert!(v.selection_survives(&s, &u));
    }

    #[test]
    fn selection_survives_a_resize() {
        let mut v = view_with(&["abcde", "fghij", "klmno"]);
        let s = sel(p(7, 3), p(7, 7), SelKind::Cell);
        let mut u = update(
            10,
            3,
            true,
            vec![row(0, "abcdefghij"), row(1, "klmno"), row(2, "")],
        );
        u.row_starts = vec![p(7, 0), p(8, 0), p(9, 0)];
        assert!(v.selection_survives(&s, &u));
        // A height change reflows too: a row that keeps its start but holds
        // other text is not a program's edit.
        let mut u = update(5, 2, true, vec![row(0, "abcde"), row(1, "ZZZZZ")]);
        u.row_starts = vec![p(7, 0), p(7, 5)];
        assert!(v.selection_survives(&s, &u));
    }

    #[test]
    fn selection_is_lost_when_its_text_is_evicted() {
        let mut v = view_with(&["abcde", "fghij", "klmno"]);
        let s = sel(p(7, 1), p(8, 2), SelKind::Cell);
        let mut u = next(&[]);
        u.oldest = p(8, 0);
        assert!(!v.selection_survives(&s, &u));
        u.oldest = p(7, 1);
        assert!(v.selection_survives(&s, &u));
    }

    #[test]
    fn selection_is_lost_on_a_screen_switch() {
        let mut v = view_with(&["abcde", "fghij", "klmno"]);
        let s = sel(p(7, 1), p(8, 2), SelKind::Cell);
        let mut u = next(&[]);
        u.row_starts = (0..3)
            .map(|r| Pos::new(ScreenView::Alternate, r, 0))
            .collect();
        assert!(!v.selection_survives(&s, &u));
    }

    #[test]
    fn selection_is_lost_when_a_live_row_changes_under_it() {
        let mut v = view_with(&["abcde", "fghij", "klmno"]);
        let s = sel(p(7, 1), p(7, 3), SelKind::Cell);
        assert!(!v.selection_survives(&s, &next(&[(0, "xbcde")])));
        // The same text is no change; a row outside the selection is fine.
        assert!(v.selection_survives(&s, &next(&[(0, "abcde")])));
        assert!(v.selection_survives(&s, &next(&[(2, "zzzzz")])));
    }

    #[test]
    fn a_range_is_lost_when_a_live_row_changes_under_it() {
        let mut v = view_with(&["abcde", "fghij", "klmno"]);
        // "gh" on the second row (line 7 wraps onto it).
        let m = PosRange::new(p(7, 6), p(7, 7));
        assert!(!v.range_survives(m, &next(&[(1, "fXhij")])));
        assert!(v.range_survives(m, &next(&[(1, "fghij")])), "same text");
        assert!(v.range_survives(m, &next(&[(2, "zzzzz")])), "another row");
        // A one-cell range is a range, not a click.
        let one = PosRange::new(p(8, 1), p(8, 1));
        assert!(!v.range_survives(one, &next(&[(2, "kXmno")])));
        // Evicted, or on another screen.
        let mut u = next(&[]);
        u.oldest = p(7, 7);
        assert!(!v.range_survives(m, &u));
        let mut u = next(&[]);
        u.row_starts = (0..3)
            .map(|r| Pos::new(ScreenView::Alternate, r, 0))
            .collect();
        assert!(!v.range_survives(m, &u));
    }

    #[test]
    fn history_rows_are_never_compared() {
        let mut v = view_with(&["abcde", "fghij", "klmno"]);
        let s = sel(p(7, 1), p(7, 3), SelKind::Cell);
        let mut u = next(&[(0, "xbcde")]);
        u.display_offset = 1;
        assert!(v.selection_survives(&s, &u));
    }

    #[test]
    fn an_empty_selection_survives_output() {
        let mut v = view_with(&["abcde", "fghij", "klmno"]);
        let click = sel(p(7, 1), p(7, 1), SelKind::Cell);
        assert!(v.selection_survives(&click, &next(&[(0, "xxxxx")])));
        let mut u = next(&[]);
        u.oldest = p(9, 0);
        assert!(v.selection_survives(&click, &u));
    }

    #[test]
    fn live_bottom_follows_live_updates_only() {
        let mut v = view_with(&["abcde", "fghij", "klmno"]);
        assert_eq!(v.live_bottom, Some(p(8, u32::MAX)));
        // Scrolled back: the live bottom stays where it was last seen.
        let mut u = next(&[]);
        u.display_offset = 4;
        u.row_starts = vec![p(3, 0), p(4, 0), p(5, 0)];
        v.apply(&u);
        assert_eq!(v.live_bottom, Some(p(8, u32::MAX)));
        // Back at the bottom, after more output.
        let mut u = next(&[]);
        u.row_starts = vec![p(9, 0), p(9, 5), p(10, 5)];
        v.apply(&u);
        assert_eq!(v.live_bottom, Some(p(10, u32::MAX)));
        // Never live yet: unknown.
        let mut v = TermView::default();
        let mut u = next(&[]);
        u.display_offset = 1;
        v.apply(&u);
        assert_eq!(v.live_bottom, None);
    }

    #[test]
    fn range_cells_maps_one_cell_ranges_too() {
        let one = PosRange::new(p(7, 6), p(7, 6));
        let got = range_cells(one, &starts(), 5).unwrap();
        assert_eq!((got.start, got.end), ((1, 1), (1, 1)));
        // Above or below the viewport: nothing.
        assert!(range_cells(PosRange::new(p(2, 0), p(2, 3)), &starts(), 5).is_none());
        assert!(range_cells(PosRange::new(p(9, 0), p(9, 0)), &starts(), 5).is_none());
    }

    #[test]
    fn cell_of_maps_wrapped_rows() {
        // Line 7 wraps onto a second row.
        let rows = vec![p(7, 0), p(7, 10), p(8, 0)];
        assert_eq!(cell_of(p(7, 12), &rows, 10), Some((1, 2)));
        assert_eq!(cell_of(p(8, 9), &rows, 10), Some((2, 9)));
        // Past its line's last row (a narrower width): that row's last cell.
        assert_eq!(cell_of(p(7, 25), &rows, 10), Some((1, 9)));
        // On the last row it may be a row below the viewport.
        assert_eq!(cell_of(p(8, 15), &rows, 10), None);
        // Above the viewport (the first row is mid-line) and below it.
        assert_eq!(cell_of(p(7, 5), &rows[1..], 10), None);
        assert_eq!(cell_of(p(9, 0), &rows, 10), None);
    }

    #[test]
    fn a_range_past_its_lines_last_row_shows_where_the_cursor_does() {
        // Line 7 ends on row 1 (a resize narrowed it): offset 12 is past it.
        let past = p(7, 12);
        assert_eq!(cell_of(past, &starts(), 5), Some((1, 4)));
        let cells = |r: PosRange| range_cells(r, &starts(), 5).map(|c| (c.start, c.end));
        assert_eq!(cells(PosRange::new(past, past)), Some(((1, 4), (1, 4))));
        assert_eq!(
            cells(PosRange::new(past, p(8, 1))),
            Some(((1, 4), (2, 1))),
            "a range from there starts on that cell"
        );
        assert_eq!(cells(PosRange::new(p(7, 1), past)), Some(((0, 1), (1, 4))));
        // On the viewport's last row the line may go on below: not shown.
        assert_eq!(cells(PosRange::new(p(8, 9), p(8, 9))), None);
    }

    /// The cells and caret of `text` (with the IME's `active` range) laid out
    /// at `col` on a row of `cols`.
    fn laid(
        text: &str,
        active: Option<std::ops::Range<usize>>,
        col: u16,
        cols: u16,
    ) -> (Vec<PreeditCell>, u16) {
        let mut cells = Vec::new();
        let p = crate::ime::Preedit {
            text: text.into(),
            active,
        };
        let caret = crate::ime::layout(&p, col, cols, &mut cells);
        (cells, caret)
    }

    /// A 10 x 6 view, row r holding "rowr", the cursor at (2, 4), and the
    /// cells of `text` laid out at the cursor.
    fn overlay_view(text: &str) -> (TermView, Vec<PreeditCell>, u16) {
        let mut v = TermView::default();
        let rows = (0..6).map(|r| row(r, &format!("row{r}"))).collect();
        let mut u = update(10, 6, true, rows);
        u.cursor.row = 2;
        u.cursor.col = 4;
        u.cursor.visible = true;
        v.apply(&u);
        let (cells, caret) = laid(text, None, 4, 10);
        (v, cells, caret)
    }

    /// A partial update of the 10 x 6 view with its cursor at (`cur_row`, `cur_col`).
    fn moved(changed: Vec<EncodedRow>, cur_row: u16, cur_col: u16) -> TermUpdate {
        let mut u = update(10, 6, false, changed);
        u.cursor.row = cur_row;
        u.cursor.col = cur_col;
        u.cursor.visible = true;
        u
    }

    /// The dirty rows, sorted (duplicates kept).
    fn dirty(v: &TermView) -> Vec<u16> {
        let mut d = v.grid.dirty_rows.clone();
        d.sort_unstable();
        d
    }

    #[test]
    fn overlay_survives_updates_and_restores_cells() {
        let (mut v, cells, caret) = overlay_view("测a");
        let original = v.grid.row(2).to_vec();
        v.set_preedit(Some((&cells, caret)));
        assert_eq!(text(&v, 2), "row2测a");
        let g = v.grid.row(2);
        assert_eq!(g[4].style.flags, flags::UNDERLINE | flags::WIDE);
        assert!(g[5].wide_spacer);
        assert_eq!(g[6].style.flags, flags::UNDERLINE);
        assert_eq!(
            (g[4].style.fg, g[4].style.bg),
            (Color::Default, Color::Default)
        );
        v.grid.dirty_rows.clear();
        v.apply(&moved(vec![row(5, "new5")], 2, 4));
        assert_eq!(text(&v, 2), "row2测a", "the preedit outlives an update");
        assert_eq!(text(&v, 5), "new5");
        assert_eq!(
            dirty(&v),
            vec![2, 5],
            "the overlay row is drawn again, and marked once"
        );
        v.grid.dirty_rows.clear();
        v.set_preedit(None);
        assert_eq!(v.grid.row(2), original.as_slice());
        assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (2, 4));
        assert_eq!(dirty(&v), vec![2]);
        // Removing it again changes nothing.
        v.grid.dirty_rows.clear();
        v.set_preedit(None);
        assert_eq!(v.grid.dirty_rows, Vec::<u16>::new());
        assert_eq!(v.grid.row(2), original.as_slice());
    }

    #[test]
    fn update_of_the_overlay_row_reapplies_on_the_new_cells() {
        let (mut v, cells, caret) = overlay_view("测a");
        v.set_preedit(Some((&cells, caret)));
        v.apply(&moved(vec![row(2, "abcdefghij")], 2, 4));
        assert_eq!(text(&v, 2), "abcd测ahij");
        assert_eq!(v.grid.cursor.col, caret);
        v.set_preedit(None);
        assert_eq!(text(&v, 2), "abcdefghij");
        assert!(v.grid.row(2).iter().all(|c| c.style == Style::default()));
    }

    #[test]
    fn cursor_moves_to_the_caret_and_back() {
        let (mut v, cells, caret) = overlay_view("ab");
        v.grid.dirty_rows.clear();
        v.set_preedit(Some((&cells, caret)));
        assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (2, 6));
        assert!(v.grid.cursor.visible);
        assert_eq!(dirty(&v), vec![2]);
        // The program's cursor is untouched while the caret shows.
        assert_eq!((v.program_cursor.row, v.program_cursor.col), (2, 4));
        // A new preedit replaces the old one; the cursor restored is the real one.
        let (cells, caret) = laid("abc", Some(1..1), 4, 10);
        v.set_preedit(Some((&cells, caret)));
        assert_eq!(text(&v, 2), "row2abc");
        assert_eq!(v.grid.cursor.col, 5);
        v.set_preedit(None);
        assert_eq!(text(&v, 2), "row2");
        assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (2, 4));
    }

    #[test]
    fn preedit_laid_out_at_the_shown_cursor_does_not_drift() {
        // A caller laying each new preedit out at the grid's cursor (the
        // caret of the one showing): the overlay still starts at the real
        // cursor, so only the cells' relative columns matter.
        let (mut v, cells, caret) = overlay_view("ab");
        v.set_preedit(Some((&cells, caret)));
        for typed in ["abc", "abcd"] {
            let (cells, caret) = laid(typed, None, v.grid.cursor.col, 10);
            v.set_preedit(Some((&cells, caret)));
            assert_eq!(text(&v, 2), format!("row2{typed}"));
        }
        assert_eq!(v.grid.cursor.col, 8);
        // `program_cursor` names the real cursor while the overlay is drawn.
        assert_eq!((v.program_cursor.row, v.program_cursor.col), (2, 4));
        let (cells, caret) = laid("xy", None, v.program_cursor.col, 10);
        v.set_preedit(Some((&cells, caret)));
        assert_eq!((text(&v, 2), v.grid.cursor.col), ("row2xy".to_owned(), 6));
        v.set_preedit(None);
        assert_eq!(v.program_cursor, v.grid.cursor);
    }

    #[test]
    fn overlay_follows_the_cursor() {
        // Output moves the cursor mid-composition: the preedit moves with it.
        let (mut v, cells, caret) = overlay_view("ab");
        v.set_preedit(Some((&cells, caret)));
        v.apply(&moved(vec![row(3, "out")], 4, 0));
        assert_eq!(text(&v, 2), "row2");
        assert_eq!(text(&v, 3), "out");
        assert_eq!(text(&v, 4), "abw4");
        assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (4, 2));
        // Near the right edge it shifts left, as `layout` does.
        v.apply(&moved(vec![], 4, 9));
        assert_eq!(text(&v, 4), "row4    ab");
        assert_eq!(
            (v.grid.row(4)[8].text.as_str(), v.grid.cursor.col),
            ("a", 9)
        );
        v.set_preedit(None);
        assert_eq!(text(&v, 4), "row4");
        assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (4, 9));
    }

    #[test]
    fn overlay_blanks_the_halves_of_wide_chars_it_cuts() {
        // "x测试" puts 测 in cols 1-2 and 试 in 3-4; a preedit at 2..4 cuts both.
        let mut v = TermView::default();
        let mut u = update(10, 1, true, vec![wide_row(0, "x", "测试")]);
        u.cursor.col = 2;
        v.apply(&u);
        let original = v.grid.row(0).to_vec();
        let (cells, caret) = laid("ab", None, 2, 10);
        v.set_preedit(Some((&cells, caret)));
        let g = v.grid.row(0);
        assert_eq!(text(&v, 0), "xab");
        // 测's base and 试's spacer are blank default cells.
        assert_eq!((g[1].text.as_str(), g[1].style), ("", Style::default()));
        assert_eq!((g[4].text.as_str(), g[4].wide_spacer), ("", false));
        assert_eq!((g[2].text.as_str(), g[3].text.as_str()), ("a", "b"));
        v.set_preedit(None);
        assert_eq!(v.grid.row(0), original.as_slice());
    }

    #[test]
    fn selection_check_ignores_the_preedit() {
        // The overlay is display only (R4): positions and the text the
        // selection and range checks compare are the real cells.
        let mut v = view_with(&["abcde", "fghij", "klmno"]);
        let starts_before = v.row_starts.clone();
        let (cells, caret) = laid("zz", None, 0, 5);
        v.set_preedit(Some((&cells, caret)));
        assert_eq!(text(&v, 0), "zzcde");
        assert_eq!(v.row_starts, starts_before);
        assert_eq!(v.pos_at(0, 1), Some(p(7, 1)));
        // Row 0 is under the preedit: its real text is still "abcde".
        let s = sel(p(7, 0), p(7, 3), SelKind::Cell);
        assert!(v.selection_survives(&s, &next(&[(0, "abcde")])));
        assert!(!v.selection_survives(&s, &next(&[(0, "zzcde")])));
        let m = PosRange::new(p(7, 0), p(7, 1));
        assert!(v.range_survives(m, &next(&[(0, "abcde")])));
        assert!(!v.range_survives(m, &next(&[(0, "zzcde")])));
    }

    #[test]
    fn overlay_redraw_reuses_buffers() {
        // Streaming output while composing: drawing the preedit again allocates nothing.
        let (mut v, cells, caret) = overlay_view("测a");
        v.set_preedit(Some((&cells, caret)));
        v.apply(&moved(vec![row(5, "out1")], 2, 4));
        let before = buffers(&v);
        let saved = v.overlay.saved_buffers();
        assert_eq!(saved.len(), 3, "row2's padding under the preedit");
        v.apply(&moved(vec![row(5, "out2")], 2, 4));
        assert_eq!(buffers(&v), before, "cell buffers were reallocated");
        assert_eq!(
            v.overlay.saved_buffers(),
            saved,
            "saved buffers were reallocated"
        );
        assert_eq!(text(&v, 2), "row2测a");
    }

    #[test]
    fn resize_drops_the_overlay() {
        let (mut v, cells, caret) = overlay_view("ab");
        v.set_preedit(Some((&cells, caret)));
        let mut u = update(12, 6, true, vec![row(2, "wider")]);
        u.cursor.row = 2;
        u.cursor.col = 1;
        v.apply(&u);
        assert_eq!(text(&v, 2), "wider");
        v.set_preedit(None);
        assert_eq!(text(&v, 2), "wider", "the old cells are not written back");
        assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (2, 1));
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
