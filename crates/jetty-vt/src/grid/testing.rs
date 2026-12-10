//! Builders, readers and an invariant checker for grid tests.

use crate::config::Size;
use crate::grid::{Cell, CellKind, Grid, Row, StyleId};

/// Builds one row of `cols` cells from `text`: `中` is a wide cell and its spacer, a final `>` writes a leading
/// spacer in the last column, a combining mark attaches to the cell before it, and a trailing `+` makes the row wrap.
pub(crate) fn row(cols: u16, text: &str) -> Row {
    let (text, wraps) = text.strip_suffix('+').map_or((text, false), |t| (t, true));
    let (text, leading_spacer) = text.strip_suffix('>').map_or((text, false), |t| (t, true));
    let mut row = Row::new(usize::from(cols), Cell::BLANK);
    let mut col = 0;
    let mut last = 0;
    for ch in text.chars() {
        if ch == '\u{301}' {
            assert!(row.push_zero_width(last, ch), "mark at column {last}");
            continue;
        }
        last = col;
        if ch == '中' {
            row.put(
                col,
                Cell::new(ch, StyleId::DEFAULT).with_kind(CellKind::Wide),
            );
            row.put(
                col + 1,
                Cell::new(' ', StyleId::DEFAULT).with_kind(CellKind::Spacer),
            );
            col += 2;
        } else {
            row.put(col, Cell::new(ch, StyleId::DEFAULT));
            col += 1;
        }
    }
    if leading_spacer {
        let at = usize::from(cols) - 1;
        row.put(
            at,
            Cell::new(' ', StyleId::DEFAULT).with_kind(CellKind::LeadingSpacer),
        );
    }
    row.set_wraps(wraps);
    row
}

/// Builds a grid from rows of text, top to bottom, scrolling the whole grid into history when the text is
/// taller than the screen. A wrapping row that scrolls up keeps its flag, continuing on the row written next, as
/// `Screen::wrap_line` leaves it.
pub(crate) fn grid(cols: u16, rows: u16, cap: usize, text: &[&str]) -> Grid {
    let mut grid = Grid::new(Size::new(cols, rows), cap);
    let last = usize::from(rows) - 1;
    for (i, line) in text.iter().enumerate() {
        if i > last {
            if grid.rows[last].wraps() {
                grid.scroll_up_continuing(0..=rows - 1, Cell::BLANK);
            } else {
                grid.scroll_up(0..=rows - 1, 1, Cell::BLANK);
            }
        }
        let at = i.min(last);
        grid.rows[at] = row(cols, line);
    }
    grid
}

/// The history rows' text, oldest first.
pub(crate) fn history_text(grid: &Grid) -> Vec<String> {
    grid.history().iter().map(Row::text).collect()
}

/// The live rows' text, top first.
pub(crate) fn screen_text(grid: &Grid) -> Vec<String> {
    grid.rows().iter().map(Row::text).collect()
}

/// The live rows that wrap.
pub(crate) fn wrapped(grid: &Grid) -> Vec<u16> {
    (0..grid.size().rows())
        .filter(|&r| grid.rows()[usize::from(r)].wraps())
        .collect()
}

/// Panics naming the first broken storage invariant.
pub(crate) fn check_invariants(grid: &Grid) {
    check_invariants_of(grid, "grid");
}

/// [`check_invariants`] for a grid called `name`: a failure names it, and its rows as "history row 3" or "live row 3".
pub(crate) fn check_invariants_of(grid: &Grid, name: &str) {
    let history = grid.history();
    assert!(
        history.len() <= history.cap(),
        "{name}: history holds more than its cap"
    );
    let mut next = history.row_start(0);
    for (i, row) in history.iter().enumerate() {
        check_pairs(row, &format!("{name}: history row {i}"));
        let start = history
            .row_start(i)
            .unwrap_or_else(|| panic!("{name}: held row {i} has no start"));
        if let Some(next) = next {
            assert_eq!(
                start, next,
                "{name}: held row {i} does not start where the row before ended"
            );
        }
        next = Some(start.after(row));
    }
    if let Some(next) = next {
        assert_eq!(
            history.live_start(),
            next,
            "{name}: the live screen does not start where history ended"
        );
    }
    for (i, row) in grid.rows().iter().enumerate() {
        check_pairs(row, &format!("{name}: live row {i}"));
    }
}

fn check_pairs(row: &Row, which: &str) {
    let cells = row.cells();
    for (col, cell) in cells.iter().enumerate() {
        match cell.kind() {
            CellKind::Wide => assert_eq!(
                cells.get(col + 1).map(|c| c.kind()),
                Some(CellKind::Spacer),
                "{which}: wide cell at {col} has no spacer"
            ),
            CellKind::LeadingSpacer => assert!(
                col + 1 == cells.len() && row.wraps(),
                "{which}: leading spacer at {col} outside the last column of a wrapping row"
            ),
            CellKind::Narrow | CellKind::Spacer => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_scrolls_text_taller_than_the_screen_into_history() {
        let grid = grid(5, 2, 9, &["a", "bcdef+", "gh", "i"]);
        assert_eq!(history_text(&grid), ["a", "bcdef"]);
        assert_eq!(screen_text(&grid), ["gh", "i"]);
        assert_eq!(wrapped(&grid), Vec::<u16>::new());
        let grid = self::grid(5, 3, 9, &["abcde+", "fg"]);
        assert_eq!(wrapped(&grid), [0]);
        check_invariants(&grid);
    }

    #[test]
    fn row_notation_builds_wide_cells_marks_and_spacers() {
        let row = row(5, "a中\u{301}b>+");
        let kinds: Vec<_> = row.cells().iter().map(|cell| cell.kind()).collect();
        assert_eq!(
            kinds,
            [
                CellKind::Narrow,
                CellKind::Wide,
                CellKind::Spacer,
                CellKind::Narrow,
                CellKind::LeadingSpacer
            ]
        );
        assert_eq!(row.zero_width(1), "\u{301}");
        assert!(row.wraps());
    }

    #[test]
    #[should_panic(expected = "has no spacer")]
    fn check_invariants_rejects_a_wide_cell_without_a_spacer() {
        let mut grid = grid(4, 1, 0, &["ab"]);
        grid.rows[0].put(
            3,
            Cell::new('中', StyleId::DEFAULT).with_kind(CellKind::Wide),
        );
        check_invariants(&grid);
    }

    #[test]
    #[should_panic(expected = "leading spacer")]
    fn check_invariants_rejects_a_leading_spacer_on_a_row_that_does_not_wrap() {
        check_invariants(&grid(4, 1, 0, &["abc>"]));
    }

    #[test]
    #[should_panic(expected = "Alternate: live row 0: leading spacer")]
    fn check_invariants_of_names_the_grid_and_counts_live_rows_from_the_top() {
        check_invariants_of(&grid(4, 2, 0, &["abc>"]), "Alternate");
    }

    #[test]
    #[should_panic(expected = "Primary: history row 0: leading spacer")]
    fn check_invariants_of_counts_history_rows_apart_from_live_rows() {
        check_invariants_of(&grid(4, 1, 5, &["abc>", "d"]), "Primary");
    }
}
