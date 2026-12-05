//! Client-side mirror of the server's visible grid.

use spike_proto::{Cell, Cursor, Rgb, Row, ServerMsg};

/// Largest accepted column or row count; protects against absurd sizes from a bad server.
pub const MAX_DIM: u16 = 1000;

const BLANK: Cell = Cell {
    ch: ' ',
    fg: Rgb(0xd8, 0xd8, 0xd8),
    bg: Rgb(0x18, 0x18, 0x18),
    flags: 0,
};

pub struct GridMirror {
    pub cols: u16,
    pub rows: u16,
    pub cells: Vec<Cell>,
    pub cursor: Cursor,
    /// Rows changed since the renderer last drained this list.
    pub dirty_rows: Vec<u16>,
    pub exited: bool,
}

impl Default for GridMirror {
    fn default() -> Self {
        Self::new()
    }
}

impl GridMirror {
    pub fn new() -> Self {
        Self {
            cols: 0,
            rows: 0,
            cells: Vec::new(),
            cursor: Cursor {
                row: 0,
                col: 0,
                visible: false,
            },
            dirty_rows: Vec::new(),
            exited: false,
        }
    }

    pub fn apply(&mut self, msg: &ServerMsg) {
        match msg {
            ServerMsg::Snapshot {
                cols,
                rows,
                lines,
                cursor,
            } => {
                self.reshape(*cols, *rows);
                self.dirty_rows.clear();
                self.dirty_rows.extend(0..self.rows);
                self.write_rows(lines);
                self.cursor = *cursor;
            }
            ServerMsg::Update {
                cols,
                rows,
                changed,
                cursor,
                ..
            } => {
                if ((*cols).min(MAX_DIM), (*rows).min(MAX_DIM)) != (self.cols, self.rows) {
                    self.reshape(*cols, *rows);
                    self.dirty_rows.extend(0..self.rows);
                }
                self.write_rows(changed);
                let rows = self.rows;
                self.dirty_rows
                    .extend(changed.iter().map(|r| r.index).filter(|&i| i < rows));
                self.cursor = *cursor;
            }
            ServerMsg::Exited => self.exited = true,
        }
    }

    pub fn row(&self, i: u16) -> &[Cell] {
        let start = i as usize * self.cols as usize;
        &self.cells[start..start + self.cols as usize]
    }

    fn reshape(&mut self, cols: u16, rows: u16) {
        self.cols = cols.min(MAX_DIM);
        self.rows = rows.min(MAX_DIM);
        self.cells.clear();
        self.cells
            .resize(self.cols as usize * self.rows as usize, BLANK);
    }

    fn write_rows(&mut self, rows: &[Row]) {
        let cols = self.cols as usize;
        for row in rows.iter().filter(|r| r.index < self.rows) {
            let start = row.index as usize * cols;
            let n = row.cells.len().min(cols);
            self.cells[start..start + n].clone_from_slice(&row.cells[..n]);
        }
    }
}
