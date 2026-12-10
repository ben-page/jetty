//! The client's copy of one terminal's screen, updated in place from
//! [`TermUpdate`]s, plus the pure helpers that map selections and pane sizes
//! onto it (tested). An input method's preedit is drawn into the grid as an
//! overlay (`overlay`).

mod overlay;

use std::collections::HashMap;

use jetty_protocol::{
    CursorView, DecodedCell, Modes, Pos, PosRange, Style, TermUpdate, TerminalId, decode_row,
};
use jetty_render::{GridView, SelRange};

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

impl TermView {
    /// Applies an update: a full update (or new dimensions) replaces the
    /// grid, changed rows are decoded into place and marked dirty. A preedit
    /// overlay is lifted off first and drawn again at the new cursor after;
    /// new dimensions drop it.
    pub fn apply(&mut self, u: &TermUpdate) {
        let g = &mut self.grid;
        if (g.cols(), g.rows()) != (u.cols, u.rows) || !g.is_consistent() {
            // New size: fresh blank cells, every row dirty. The saved cells
            // belong to the old grid and the layout to the old width.
            self.overlay.discard();
            g.resize(u.cols, u.rows);
        } else {
            self.overlay.lift(g, self.program_cursor);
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
            let dst = g.row_mut(row.index);
            if dst.len() == cols {
                for (d, s) in dst.iter_mut().zip(self.scratch.iter()) {
                    copy_cell(d, s);
                }
                if let Some(c) = self.covered.get_mut(usize::from(row.index)) {
                    *c = true;
                }
            }
        }
        if u.full {
            // The protocol sends every row in a full update; blank any that
            // are missing rather than keep stale text.
            for (r, _) in self.covered.iter().enumerate().filter(|(_, c)| !**c) {
                let dst = g.row_mut(u16::try_from(r).unwrap_or(u16::MAX));
                dst.iter_mut().for_each(blank_cell);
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
        self.overlay.draw(&mut self.grid, u.cursor);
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
        self.overlay.lift(&mut self.grid, self.program_cursor);
        match overlay {
            Some((cells, caret)) if !cells.is_empty() => {
                self.overlay.set(cells, caret);
                self.overlay.draw(&mut self.grid, self.program_cursor);
            }
            _ => self.overlay.discard(),
        }
    }

    /// Whether a preedit overlay is set: drawn, or waiting for the cursor to
    /// be on screen. A new size (or an inconsistent grid) drops it.
    #[must_use]
    pub fn has_preedit(&self) -> bool {
        self.overlay.is_set()
    }

    /// Whether a preedit overlay is drawn, so `grid.cursor` is its caret.
    #[must_use]
    pub fn preedit_drawn(&self) -> bool {
        self.overlay.is_drawn()
    }

    /// The position of the cell at viewport (`row`, `col`): its row's start
    /// plus the column. `None` outside the grid.
    #[must_use]
    pub fn pos_at(&self, row: u16, col: u16) -> Option<Pos> {
        pos_at(&self.row_starts, self.grid.cols(), row, col)
    }

    /// `span`, a word around `click`, less one trailing `.`, `:` or `,`: the
    /// end of a sentence or a list, not part of the path or URL before it.
    /// Kept when the word is that one character, when `click` is on it, or
    /// when the viewport does not show it.
    #[must_use]
    pub fn trim_word_end(&self, span: PosRange, click: Pos) -> PosRange {
        let end = span.end;
        if end <= span.start || end == click || end.offset == 0 {
            return span;
        }
        let trailing = cell_of(end, &self.row_starts, self.grid.cols())
            .and_then(|(row, col)| self.grid.row(row).get(usize::from(col)))
            .is_some_and(|c| matches!(c.text.as_str(), "." | ":" | ","));
        if trailing {
            PosRange::new(span.start, Pos::new(end.screen, end.line, end.offset - 1))
        } else {
            span
        }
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
        // Clamped to what was held before `u`; `u.oldest` then decides.
        self.range_survives(sel.range_within(self.oldest), u)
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
        if (u.cols, u.rows) != (self.grid.cols(), self.grid.rows()) || !self.grid.is_consistent() {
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
            let Some(old) = self.grid.cells().get(from..from + cols) else {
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
/// it is empty. A block keeps each corner's column, also for a corner
/// scrolled out of view: its offset into its line, modulo `cols` (rows of a
/// wrapped line are `cols` cells each, except where a wide character wrapped
/// early).
#[must_use]
pub fn sel_range(sel: &Selection, row_starts: &[Pos], cols: u16) -> Option<SelRange> {
    if sel.is_empty() {
        return None;
    }
    let range = sel.range();
    let mut cells = range_cells(range, row_starts, cols)?;
    if sel.is_block() {
        let column = |pos: Pos| {
            cell_of(pos, row_starts, cols).map_or_else(
                || u16::try_from(pos.offset % u32::from(cols)).unwrap_or(0),
                |(_, col)| col,
            )
        };
        cells.start.1 = column(range.start);
        cells.end.1 = column(range.end);
        cells.block = true;
    }
    Some(cells)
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

    /// The size last sent for `term`, if any.
    #[must_use]
    pub fn last(&self, term: TerminalId) -> Option<(u16, u16)> {
        self.0.get(&term).copied()
    }

    /// Forgets what was sent for `term`, so its next size goes out even if
    /// unchanged (after the Overview's preview gave it another size).
    pub fn forget(&mut self, term: TerminalId) {
        self.0.remove(&term);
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
mod tests;
