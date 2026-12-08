//! `Viewport`: which rows of the active screen the host is showing, scrolled back into history or live.

use crate::grid::{Grid, Row};

/// The scrolled-back view. Body: plan 04; until then the view is always the live screen.
#[derive(Debug, Default)]
pub(crate) struct Viewport {}

impl Viewport {
    /// Scrolls `delta` rows into history (negative: toward live).
    #[expect(clippy::unused_self, reason = "body: plan 04")]
    pub(crate) fn scroll(&mut self, _grid: &Grid, _delta: i64) {}

    /// Returns to the live screen.
    #[expect(clippy::unused_self, reason = "body: plan 04")]
    pub(crate) fn scroll_to_bottom(&mut self) {}

    /// How many rows into history the view is.
    #[expect(clippy::unused_self, reason = "body: plan 04")]
    pub(crate) fn offset(&self, _grid: &Grid) -> usize {
        0
    }

    /// The row shown at screen row `row`.
    #[expect(clippy::unused_self, reason = "body: plan 04")]
    pub(crate) fn row<'g>(&self, grid: &'g Grid, row: u16) -> Option<&'g Row> {
        grid.rows().get(usize::from(row))
    }

    /// Appends the screen rows that changed to `out`; returns whether every row did.
    #[expect(clippy::unused_self, reason = "body: plan 04")]
    pub(crate) fn take_damage(&mut self, grid: &mut Grid, out: &mut Vec<u16>) -> bool {
        grid.take_damage(out)
    }
}
