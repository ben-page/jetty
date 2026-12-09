//! Re-splitting logical lines into rows of a new width.

use std::sync::Arc;

use super::super::position::LineOffset;
use super::super::{Cell, CellKind, MarkKinds, Row};

/// Rows of the new width, with where each starts in its line.
pub(super) struct Rewrapped {
    pub(super) rows: Vec<Row>,
    pub(super) starts: Vec<LineOffset>,
    /// Consumed rows whose buffers are free for the caller to reuse.
    pub(super) spare: Vec<Row>,
}

/// The shell metadata of an input row that has not yet reached an output row.
struct Metadata {
    marks: MarkKinds,
    exit_status: Option<i32>,
    cwd: Option<Arc<[u8]>>,
}

/// Rewraps rows fed in order, reusing the buffers of rows it has consumed before allocating new ones.
pub(super) struct Rewrapper {
    cols: usize,
    first: LineOffset,
    rows: Vec<Row>,
    starts: Vec<LineOffset>,
    spare: Vec<Row>,
    /// Cells written into the last output row.
    fill: usize,
    /// Whether the last input row wrapped, so the next one continues its line.
    continuing: bool,
    pending: Option<Metadata>,
}

impl Rewrapper {
    /// A rewrapper emitting rows `cols` wide whose first row starts at `first`. `cols` must be at least 1.
    pub(super) fn new(cols: u16, first: LineOffset) -> Self {
        Self {
            cols: usize::from(cols),
            first,
            rows: Vec::new(),
            starts: Vec::new(),
            spare: Vec::new(),
            fill: 0,
            continuing: false,
            pending: None,
        }
    }

    /// Offers a row whose cells are not input, to be reused as output.
    pub(super) fn recycle(&mut self, row: Row) {
        self.spare.push(row);
    }

    /// Consumes the next input row.
    pub(super) fn push(&mut self, row: Row) {
        if !self.continuing {
            self.open_row();
        }
        self.continuing = row.wraps();
        self.pending = Some(Metadata {
            marks: row.marks(),
            exit_status: row.exit_status(),
            cwd: row.cwd().cloned(),
        });
        self.copy_content(&row);
        self.apply_metadata();
        self.spare.push(row);
    }

    pub(super) fn finish(self) -> Rewrapped {
        Rewrapped {
            rows: self.rows,
            starts: self.starts,
            spare: self.spare,
        }
    }

    /// Writes the cells a row adds to its line ([`Row::reflow_len`]).
    fn copy_content(&mut self, row: &Row) {
        let cells = row.cells();
        let end = row.reflow_len();
        for (col, &cell) in cells[..end].iter().enumerate() {
            match cell.kind() {
                CellKind::Narrow => self.put(cell, row.zero_width(col)),
                CellKind::Wide => self.put_wide(cell, row.zero_width(col)),
                CellKind::Spacer | CellKind::LeadingSpacer => {}
            }
        }
    }

    fn put(&mut self, cell: Cell, marks: &str) {
        if self.fill == self.cols {
            self.wrap();
        }
        self.apply_metadata();
        self.write(cell, marks);
    }

    /// A wide character that would start in the last column leaves a leading spacer there and moves to the next
    /// row. In one column it cannot fit at all, so it becomes two blanks in its style (its marks are dropped), which
    /// keeps every later offset of the line where it was.
    fn put_wide(&mut self, cell: Cell, marks: &str) {
        if self.cols == 1 {
            let blank = Cell::new(' ', cell.style());
            self.put(blank, "");
            self.put(blank, "");
            return;
        }
        if self.fill == self.cols {
            self.wrap();
        } else if self.fill + 1 == self.cols {
            self.write(
                Cell::new(' ', cell.style()).with_kind(CellKind::LeadingSpacer),
                "",
            );
            self.wrap();
        }
        self.apply_metadata();
        self.write(cell, marks);
        self.write(Cell::new(' ', cell.style()).with_kind(CellKind::Spacer), "");
    }

    fn write(&mut self, cell: Cell, marks: &str) {
        let col = self.fill;
        if let Some(row) = self.rows.last_mut() {
            row.put(col, cell);
            for mark in marks.chars() {
                row.push_zero_width(col, mark);
            }
        }
        self.fill += 1;
    }

    /// Gives the pending metadata to the last output row: marks union, a later exit status wins.
    fn apply_metadata(&mut self) {
        let (Some(pending), Some(row)) = (self.pending.take(), self.rows.last_mut()) else {
            return;
        };
        row.set_marks(row.marks() | pending.marks);
        if pending.exit_status.is_some() {
            row.set_exit_status(pending.exit_status);
        }
        // Latest wins: a later mark replaces the folder even with none.
        if !pending.marks.is_empty() {
            row.set_cwd(pending.cwd);
        }
    }

    /// Ends the last output row as one that continues on the next.
    fn wrap(&mut self) {
        if let Some(row) = self.rows.last_mut() {
            row.set_wraps(true);
        }
        self.open_row();
    }

    fn open_row(&mut self) {
        let start = match (self.starts.last(), self.rows.last()) {
            (Some(&start), Some(row)) => start.after(row),
            _ => self.first,
        };
        let row = take_row(&mut self.spare, self.cols);
        self.rows.push(row);
        self.starts.push(start);
        self.fill = 0;
    }
}

/// A blank row of `width` cells, reusing a buffer from `spare` when there is one.
pub(super) fn take_row(spare: &mut Vec<Row>, width: usize) -> Row {
    match spare.pop() {
        Some(mut row) => {
            row.reset(width, Cell::BLANK);
            row
        }
        None => Row::new(width, Cell::BLANK),
    }
}
