//! Helpers shared by the operation tests.

use jetty_vt::{Cell, Style, Terminal};

pub use crate::shared::{feed, row_text, terminal};

/// A terminal of `cols` x `rows` that has been fed `bytes`.
pub fn run(cols: u16, rows: u16, bytes: &[u8]) -> Terminal {
    let mut terminal = terminal(cols, rows);
    feed(&mut terminal, bytes);
    terminal
}

/// The text of screen row `row`: characters only, trailing spaces trimmed.
pub fn text(terminal: &Terminal, row: usize) -> String {
    row_text(&terminal.grid().rows()[row])
}

/// The cursor as `(row, column, pending wrap)`.
pub fn at(terminal: &Terminal) -> (u16, u16, bool) {
    let cursor = terminal.cursor();
    (cursor.row, cursor.col, cursor.pending_wrap)
}

/// The style of the cell at `row`, `col`.
pub fn style(terminal: &Terminal, row: usize, col: usize) -> Style {
    let id = terminal.grid().rows()[row].cells()[col].style();
    *terminal.styles().get(id)
}

/// The cell at `row`, `col`.
pub fn cell(terminal: &Terminal, row: usize, col: usize) -> Cell {
    terminal.grid().rows()[row].cells()[col]
}

/// The text of every screen row, in order.
pub fn rows(terminal: &Terminal) -> Vec<String> {
    (0..terminal.grid().rows().len())
        .map(|row| text(terminal, row))
        .collect()
}

/// The text of every scrollback row, oldest first.
pub fn history_text(terminal: &Terminal) -> Vec<String> {
    terminal.grid().history().iter().map(row_text).collect()
}
