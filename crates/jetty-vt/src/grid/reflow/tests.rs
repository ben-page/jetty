//! Tests for resizing a grid.

use super::super::{Cell, CellKind, LineOffset, MarkKinds, Point};
use super::*;
use crate::config::Size;
use crate::grid::testing::{check_invariants, grid, history_text, row, screen_text, wrapped};

fn cursor(row: u16, col: u16) -> GridCursor {
    GridCursor {
        row,
        col,
        pending_wrap: false,
    }
}

fn pending(row: u16, col: u16) -> GridCursor {
    GridCursor {
        pending_wrap: true,
        ..cursor(row, col)
    }
}

#[test]
fn rows_shrink_pushes_only_to_keep_the_cursor() {
    let mut grid = grid(5, 4, 10, &["a", "b", "c", "d"]);
    let resized = grid.resize_rows(2, cursor(3, 1));
    assert_eq!(resized.cursor, cursor(1, 1));
    assert_eq!(resized.moved, -2);
    assert_eq!(screen_text(&grid), ["c", "d"]);
    assert_eq!(history_text(&grid), ["a", "b"]);
    check_invariants(&grid);
}

#[test]
fn rows_shrink_pushes_top_rows_before_dropping_text_below_the_cursor() {
    let mut grid = grid(5, 4, 10, &["a", "b", "c", "d"]);
    let resized = grid.resize_rows(2, cursor(1, 0));
    assert_eq!(resized.cursor, cursor(0, 0));
    assert_eq!(resized.moved, -1);
    assert_eq!(screen_text(&grid), ["b", "c"]);
    assert_eq!(history_text(&grid), ["a"]);
    check_invariants(&grid);
}

#[test]
fn rows_shrink_drops_blank_rows_below_the_cursor_first() {
    let mut grid = grid(5, 5, 10, &["a", "b", "c"]);
    let resized = grid.resize_rows(2, cursor(1, 0));
    assert_eq!(resized.cursor, cursor(0, 0));
    assert_eq!(resized.moved, -1);
    assert_eq!(screen_text(&grid), ["b", "c"]);
    assert_eq!(history_text(&grid), ["a"]);
    check_invariants(&grid);
}

#[test]
fn rows_shrink_keeps_a_styled_blank_row_below_the_cursor() {
    let mut grid = grid(5, 3, 10, &["a", "b"]);
    let styled = Cell::new(' ', crate::grid::StyleId(1));
    grid.rows[2].fill(0..1, styled);
    let resized = grid.resize_rows(2, cursor(1, 0));
    assert_eq!(resized.cursor, cursor(0, 0));
    assert_eq!(screen_text(&grid), ["b", ""]);
    assert_eq!(grid.rows()[1].cells()[0], styled);
    assert_eq!(history_text(&grid), ["a"]);
    check_invariants(&grid);
}

#[test]
fn rows_shrink_trims_a_blank_row_a_line_wrapped_onto() {
    let mut grid = grid(5, 3, 10, &["abcde+", ""]);
    let _ = grid.resize_rows(1, cursor(0, 4));
    assert_eq!(screen_text(&grid), ["abcde"]);
    assert_eq!(wrapped(&grid), Vec::<u16>::new());
    check_invariants(&grid);
}

#[test]
fn rows_shrink_ends_the_line_at_the_last_kept_row() {
    let mut grid = grid(5, 4, 10, &["abcde+", "fgh"]);
    let _ = grid.resize_rows(1, cursor(0, 0));
    assert_eq!(screen_text(&grid), ["abcde"]);
    assert_eq!(wrapped(&grid), Vec::<u16>::new());
    check_invariants(&grid);
}

#[test]
fn rows_shrink_blanks_the_leading_spacer_of_the_last_kept_row() {
    let mut grid = grid(5, 3, 10, &["abcd>+", "中"]);
    let _ = grid.resize_rows(1, cursor(0, 0));
    assert_eq!(grid.rows()[0].cells()[4].kind(), CellKind::Narrow);
    assert_eq!(wrapped(&grid), Vec::<u16>::new());
    check_invariants(&grid);
}

#[test]
fn rows_grow_pulls_from_history() {
    let mut grid = grid(5, 2, 10, &["a", "b", "c", "d"]);
    let resized = grid.resize_rows(4, cursor(1, 1));
    assert_eq!(resized.cursor, cursor(3, 1));
    assert_eq!(resized.moved, 2);
    assert_eq!(screen_text(&grid), ["a", "b", "c", "d"]);
    assert_eq!(history_text(&grid), Vec::<String>::new());
    check_invariants(&grid);
}

#[test]
fn rows_grow_past_history_appends_blank_rows() {
    let mut grid = grid(5, 2, 10, &["a", "b", "c"]);
    let resized = grid.resize_rows(4, cursor(1, 1));
    assert_eq!(screen_text(&grid), ["a", "b", "c", ""]);
    assert_eq!(resized.cursor, cursor(2, 1));
    assert_eq!(resized.moved, 1);
    check_invariants(&grid);
}

#[test]
fn rows_resize_keeps_numbers() {
    let mut grid = grid(5, 2, 10, &["a", "b", "c"]);
    let p = grid.position_at(Point { row: -1, col: 0 }).unwrap();
    let _ = grid.resize_rows(3, cursor(1, 0));
    assert_eq!(grid.locate(p), Some(Point { row: 0, col: 0 }));
    check_invariants(&grid);
}

#[test]
fn rows_shrink_with_cap_zero_drops_rows() {
    let mut grid = grid(5, 3, 0, &["a", "b", "c"]);
    let _ = grid.resize_rows(1, cursor(2, 1));
    assert_eq!(screen_text(&grid), ["c"]);
    assert_eq!(history_text(&grid), Vec::<String>::new());
    assert_eq!(
        grid.history().live_start(),
        LineOffset { line: 2, offset: 0 }
    );
}

#[test]
fn truncate_clamps_the_cursor_and_blanks_a_split_wide_char() {
    let mut grid = grid(5, 1, 0, &["abc中"]);
    let cursor_after = grid.resize_cols(4, ColumnResize::Truncate, cursor(0, 4));
    assert_eq!(cursor_after, cursor(0, 3));
    let cell = grid.rows()[0].cells()[3];
    assert_eq!((cell, cell.kind()), (Cell::BLANK, CellKind::Narrow));
    check_invariants(&grid);

    let mut grid = self::grid(4, 1, 0, &["abcd"]);
    let cursor_after = grid.resize_cols(6, ColumnResize::Truncate, pending(0, 3));
    assert_eq!(cursor_after, cursor(0, 4));
}

#[test]
#[cfg_attr(debug_assertions, should_panic(expected = "needs an empty history"))]
fn truncate_needs_an_empty_history() {
    let mut grid = grid(6, 2, 10, &["abcdef+", "ghijkl", "m"]);
    let _ = grid.resize_cols(4, ColumnResize::Truncate, cursor(1, 0));
}

fn reflow(grid: &mut Grid, cols: u16, at: GridCursor) -> GridCursor {
    let cursor = grid.resize_cols(cols, ColumnResize::Reflow, at);
    check_invariants(grid);
    cursor
}

fn at(line: u64, offset: u32) -> LineOffset {
    LineOffset { line, offset }
}

#[test]
fn shrink_rewraps_a_long_line() {
    let mut grid = grid(10, 3, 10, &["abcdefgh"]);
    let after = reflow(&mut grid, 5, cursor(0, 8));
    assert_eq!(screen_text(&grid), ["abcde", "fgh", ""]);
    assert_eq!(wrapped(&grid), [0]);
    assert_eq!(after, cursor(1, 3));
}

#[test]
fn grow_joins_soft_wrapped_rows() {
    let mut grid = grid(5, 3, 10, &["abcde+", "fgh"]);
    let after = reflow(&mut grid, 10, cursor(1, 3));
    assert_eq!(screen_text(&grid), ["abcdefgh", "", ""]);
    assert_eq!(wrapped(&grid), Vec::<u16>::new());
    assert_eq!(after, cursor(0, 8));
}

#[test]
fn hard_breaks_stay() {
    let mut grid = grid(5, 3, 10, &["abc", "def"]);
    let after = reflow(&mut grid, 10, cursor(1, 3));
    assert_eq!(screen_text(&grid), ["abc", "def", ""]);
    assert_eq!(after, cursor(1, 3));
}

#[test]
fn trailing_blanks_are_not_wrapped() {
    let mut grid = grid(10, 2, 10, &["ab"]);
    reflow(&mut grid, 3, cursor(1, 0));
    assert_eq!(screen_text(&grid), ["ab", ""]);
    assert_eq!(wrapped(&grid), Vec::<u16>::new());
}

#[test]
fn interior_blanks_are_kept() {
    let mut grid = grid(10, 3, 10, &["a   b"]);
    reflow(&mut grid, 2, cursor(0, 5));
    assert_eq!(screen_text(&grid), ["a", "", "b"]);
    assert_eq!(wrapped(&grid), [0, 1]);
}

#[test]
fn a_wide_char_moves_whole() {
    let mut grid = grid(6, 3, 10, &["ab中cd"]);
    let after = reflow(&mut grid, 3, pending(0, 5));
    assert_eq!(screen_text(&grid), ["ab", "中c", "d"]);
    let kind = |row: usize, col: usize| grid.rows()[row].cells()[col].kind();
    assert_eq!(kind(0, 2), CellKind::LeadingSpacer);
    assert_eq!(kind(1, 0), CellKind::Wide);
    assert_eq!(after, cursor(2, 1));
}

#[test]
fn leading_spacers_are_dropped_when_joining() {
    let mut grid = grid(5, 2, 10, &["abcd>+", "中"]);
    let after = reflow(&mut grid, 10, cursor(1, 2));
    assert_eq!(screen_text(&grid), ["abcd中", ""]);
    assert_eq!(grid.rows()[0].cells()[4].kind(), CellKind::Wide);
    assert_eq!(after, cursor(0, 6));
}

#[test]
fn zero_width_marks_move_with_their_cells() {
    let mut grid = grid(4, 3, 10, &["abce\u{301}+", "f"]);
    reflow(&mut grid, 2, cursor(1, 1));
    assert_eq!(screen_text(&grid), ["ab", "ce", "f"]);
    assert_eq!(grid.rows()[1].zero_width(1), "\u{301}");
}

#[test]
fn a_blank_carrying_a_mark_is_not_trailing() {
    let mut grid = grid(4, 2, 10, &["a \u{301}", "b"]);
    reflow(&mut grid, 3, cursor(0, 0));
    assert_eq!(grid.rows()[0].zero_width(1), "\u{301}");
}

#[test]
fn the_last_kept_row_does_not_wrap() {
    let mut grid = grid(10, 2, 10, &["abcdefghij"]);
    reflow(&mut grid, 3, cursor(0, 0));
    assert_eq!(screen_text(&grid), ["abc", "def"]);
    assert!(!grid.rows()[1].wraps());
    check_invariants(&grid);
}

#[test]
fn the_last_kept_row_blanks_a_leading_spacer() {
    let mut grid = grid(6, 2, 10, &["x", "abcd中"]);
    reflow(&mut grid, 5, cursor(0, 0));
    assert_eq!(screen_text(&grid), ["x", "abcd"]);
    assert_eq!(grid.rows()[1].cells()[4].kind(), CellKind::Narrow);
    assert_eq!(wrapped(&grid), Vec::<u16>::new());
}

#[test]
fn shell_marks_move_with_their_first_cell() {
    let mut grid = grid(6, 3, 10, &["ab", "cdefgh"]);
    grid.rows[1].set_marks(MarkKinds::PROMPT | MarkKinds::COMMAND_END);
    grid.rows[1].set_exit_status(Some(2));
    reflow(&mut grid, 3, cursor(2, 0));
    let rows = grid.rows();
    assert_eq!(history_text(&grid), ["ab"]);
    assert_eq!(rows[0].text(), "cde");
    assert_eq!(rows[0].marks(), MarkKinds::PROMPT | MarkKinds::COMMAND_END);
    assert_eq!(rows[0].exit_status(), Some(2));
    assert_eq!(rows[1].text(), "fgh");
    assert_eq!(rows[1].marks(), MarkKinds::empty());
    assert_eq!(rows[1].exit_status(), None);
}

#[test]
fn the_cursor_after_the_last_char_becomes_a_pending_wrap() {
    let mut grid = grid(10, 1, 10, &["abcde"]);
    assert_eq!(reflow(&mut grid, 5, cursor(0, 5)), pending(0, 4));
}

#[test]
fn a_pending_wrap_moves_after_its_char() {
    let mut grid = grid(5, 1, 10, &["abcde"]);
    assert_eq!(reflow(&mut grid, 10, pending(0, 4)), cursor(0, 5));
}

#[test]
fn a_cursor_in_blank_space_is_clamped() {
    let mut grid = grid(10, 1, 10, &["ab"]);
    assert_eq!(reflow(&mut grid, 5, cursor(0, 8)), cursor(0, 4));
}

#[test]
fn the_screen_top_keeps_its_text() {
    let mut grid = grid(5, 2, 10, &["a", "bcdef+", "gh"]);
    let after = reflow(&mut grid, 10, cursor(1, 2));
    assert_eq!(history_text(&grid), ["a"]);
    assert_eq!(screen_text(&grid), ["bcdefgh", ""]);
    assert_eq!(after, cursor(0, 7));
}

#[test]
fn overflow_pushes_into_history() {
    let mut grid = grid(10, 2, 10, &["0123456789", "ab"]);
    let after = reflow(&mut grid, 5, cursor(1, 2));
    assert_eq!(history_text(&grid), ["01234"]);
    assert_eq!(screen_text(&grid), ["56789", "ab"]);
    assert_eq!(after, cursor(1, 2));
}

#[test]
fn blank_rows_below_the_cursor_are_not_content() {
    let mut grid = grid(5, 4, 10, &["abcde+", "fgh"]);
    let after = reflow(&mut grid, 4, cursor(1, 3));
    assert_eq!(history_text(&grid), Vec::<String>::new());
    assert_eq!(screen_text(&grid), ["abcd", "efgh", "", ""]);
    assert_eq!(after, pending(1, 3));
}

#[test]
fn history_is_reflowed() {
    let mut grid = grid(5, 2, 10, &["abcde+", "fgh", "x", "y"]);
    reflow(&mut grid, 10, cursor(1, 1));
    assert_eq!(history_text(&grid), ["abcdefgh"]);
    assert_eq!(screen_text(&grid), ["x", "y"]);
}

#[test]
fn reflow_respects_the_history_cap() {
    let mut grid = grid(10, 1, 2, &["abcdefghij", "k"]);
    reflow(&mut grid, 2, cursor(0, 1));
    assert_eq!(history_text(&grid), ["gh", "ij"]);
    assert_eq!(grid.history().row_start(0), Some(at(0, 6)));
    assert_eq!(screen_text(&grid), ["k"]);
}

#[test]
fn positions_survive_reflow() {
    let mut grid = grid(10, 3, 10, &["abcdefgh", "xy"]);
    let h = grid.position_at(Point { row: 0, col: 7 }).unwrap();
    let y = grid.position_at(Point { row: 1, col: 1 }).unwrap();
    reflow(&mut grid, 3, cursor(1, 2));
    assert_eq!(history_text(&grid), ["abc"]);
    assert_eq!(screen_text(&grid), ["def", "gh", "xy"]);
    assert_eq!(grid.locate(h), Some(Point { row: 1, col: 1 }));
    assert_eq!(grid.locate(y), Some(Point { row: 2, col: 1 }));
    reflow(&mut grid, 10, cursor(2, 1));
    assert_eq!(grid.locate(h), Some(Point { row: 0, col: 7 }));
    assert_eq!(grid.locate(y), Some(Point { row: 1, col: 1 }));
}

#[test]
fn one_column_round_trip_keeps_pairs_valid() {
    let mut grid = grid(4, 2, 10, &["a中e\u{301}"]);
    reflow(&mut grid, 1, pending(0, 3));
    let first = history_text(&grid)
        .into_iter()
        .chain(screen_text(&grid))
        .next();
    assert_eq!(first.as_deref(), Some("a"));
    let text: Vec<String> = history_text(&grid)
        .into_iter()
        .chain(screen_text(&grid))
        .collect();
    assert_eq!(text, ["a", "", "", "e"]);
    reflow(&mut grid, 4, cursor(0, 0));
    assert_eq!(screen_text(&grid), ["a  e", ""]);
}

#[test]
fn reflow_of_a_megabyte_line_keeps_the_held_tail() {
    const LEN: usize = 1_048_576;
    let mut grid = Grid::new(Size::new(100, 2), 10_000);
    let rows = LEN.div_ceil(100);
    for index in 0..rows {
        if index >= 2 {
            // The row moved up continues on the row that opened.
            grid.scroll_up_continuing(0..=1, Cell::BLANK);
        }
        let wraps = if index + 1 == rows { "" } else { "+" };
        grid.rows[index.min(1)] = row(100, &format!("{}{wraps}", "x".repeat(100)));
    }
    let before = grid.position_at(Point { row: 1, col: 3 }).unwrap();
    let after = reflow(&mut grid, 50, cursor(1, 3));
    assert_eq!(grid.history().len(), 10_000);
    let mut previous = grid.history().row_start(0).unwrap();
    for index in 1..grid.history().len() {
        let start = grid.history().row_start(index).unwrap();
        assert_eq!((start.line, start.offset - previous.offset), (0, 50));
        previous = start;
    }
    let full = "x".repeat(50);
    assert!(grid.history().iter().all(|r| r.wraps() && r.text() == full));
    assert_eq!(grid.history().live_start().offset, previous.offset + 50);
    let point = grid.locate(before).unwrap();
    assert_eq!(grid.position_at(point), Some(before));
    assert_eq!(i64::from(after.row), point.row);
}
