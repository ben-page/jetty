//! Resizing a grid.

use super::{Cell, CellKind, Grid, Row};
use crate::config::Size;

impl Grid {
    /// Gives the grid `size`: rows are added or dropped at the bottom and every row is cut or padded to the new
    /// width. A wide character cut in half is blanked. The text does not reflow and history is untouched.
    /// Body: plan 04.
    pub(crate) fn resize(&mut self, size: Size) {
        let cols = usize::from(size.cols());
        self.rows
            .resize_with(usize::from(size.rows()), || Row::new(cols, Cell::BLANK));
        for row in &mut self.rows {
            row.resize(cols, Cell::BLANK);
            let cut_head = row
                .cells()
                .last()
                .filter(|cell| cell.kind() == CellKind::Wide)
                .map(|cell| Cell::new(' ', cell.style()));
            if let Some(blank) = cut_head {
                row.fill(cols - 1..cols, blank);
            }
        }
        self.size = size;
        self.damage.resize(size.rows());
    }
}
