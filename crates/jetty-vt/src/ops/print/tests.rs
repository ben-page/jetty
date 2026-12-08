use super::*;
use crate::config::Size;
use crate::grid::Row;
use crate::state::Screen;
use crate::width::{Width, width};

const AW: PrintOpts = PrintOpts {
    autowrap: true,
    insert: false,
};
const NO_AW: PrintOpts = PrintOpts {
    autowrap: false,
    insert: false,
};

fn screen(cols: u16, rows: u16) -> Screen {
    Screen::new(Size::new(cols, rows), 100)
}

fn print_str(screen: &mut Screen, text: &str, opts: PrintOpts) {
    for c in text.chars() {
        match width(c) {
            Some(width) => write_char(screen, c, width, opts),
            None => panic!("unprintable {c:?}"),
        }
    }
}

fn at(screen: &Screen) -> (u16, u16) {
    (screen.cursor.row, screen.cursor.col)
}

fn lines(screen: &Screen) -> Vec<String> {
    (0..screen.grid.size().rows())
        .map(|row| screen.grid.text(row))
        .collect()
}

fn cell(screen: &Screen, row: u16, col: usize) -> Cell {
    screen.grid.rows()[usize::from(row)].cells()[col]
}

#[test]
fn printing_at_the_last_column_sets_pending_wrap() {
    let mut screen = screen(5, 2);
    print_str(&mut screen, "abcde", AW);
    assert_eq!(lines(&screen), ["abcde", ""]);
    assert_eq!(at(&screen), (0, 4));
    assert!(screen.cursor.pending_wrap);
}

#[test]
fn pending_wrap_wraps_on_the_next_print() {
    let mut screen = screen(5, 2);
    print_str(&mut screen, "abcdef", AW);
    assert_eq!(lines(&screen), ["abcde", "f"]);
    assert!(screen.grid.rows()[0].wraps());
    assert_eq!(at(&screen), (1, 1));
    assert!(!screen.cursor.pending_wrap);
}

#[test]
fn autowrap_off_overwrites_the_last_column() {
    let mut screen = screen(5, 2);
    print_str(&mut screen, "abcdefg", NO_AW);
    assert_eq!(lines(&screen), ["abcdg", ""]);
    assert_eq!(at(&screen), (0, 4));
    assert!(!screen.cursor.pending_wrap);
    assert!(!screen.grid.rows()[0].wraps());
}

#[test]
fn wide_char_takes_two_cells() {
    let mut screen = screen(6, 1);
    print_str(&mut screen, "a中b", AW);
    assert_eq!(cell(&screen, 0, 1).kind(), CellKind::Wide);
    assert_eq!(cell(&screen, 0, 2).kind(), CellKind::Spacer);
    assert_eq!(cell(&screen, 0, 3).ch(), 'b');
    assert_eq!(at(&screen), (0, 4));
}

#[test]
fn wide_char_at_the_right_edge_leaves_a_leading_spacer() {
    let mut screen = screen(5, 2);
    print_str(&mut screen, "abcd中", AW);
    assert_eq!(cell(&screen, 0, 4).kind(), CellKind::LeadingSpacer);
    assert!(screen.grid.rows()[0].wraps());
    assert_eq!(cell(&screen, 1, 0).kind(), CellKind::Wide);
    assert_eq!(cell(&screen, 1, 0).ch(), '中');
    assert_eq!(at(&screen), (1, 2));
}

// Ruling pending verification (Task 9): xterm dotext() puts the character at cols-2 when autowrap is off.
#[test]
fn wide_char_at_the_right_edge_without_autowrap() {
    let mut screen = screen(5, 1);
    print_str(&mut screen, "abc", NO_AW);
    print_str(&mut screen, "中", NO_AW);
    assert_eq!(lines(&screen), ["abc中"]);
    assert_eq!(at(&screen), (0, 4));
    assert!(!screen.cursor.pending_wrap);
}

#[test]
fn overwriting_either_half_clears_the_other() {
    let mut screen = screen(6, 1);
    print_str(&mut screen, "中", AW);
    screen.carriage_return();
    print_str(&mut screen, "x", AW);
    assert_eq!(cell(&screen, 0, 1), Cell::BLANK);
    assert_eq!(cell(&screen, 0, 0).ch(), 'x');

    let mut screen = self::screen(6, 1);
    print_str(&mut screen, "a中", AW);
    screen.backspace();
    print_str(&mut screen, "x", AW);
    assert_eq!(cell(&screen, 0, 1), Cell::BLANK);
    assert_eq!(cell(&screen, 0, 2).ch(), 'x');
    assert_eq!(cell(&screen, 0, 2).kind(), CellKind::Narrow);
}

#[test]
fn overwriting_a_wide_char_with_a_wide_char_shifted_by_one() {
    let mut screen = screen(6, 1);
    print_str(&mut screen, "中中", AW);
    screen.cursor.col = 1;
    print_str(&mut screen, "文", AW);
    assert_eq!(cell(&screen, 0, 0), Cell::BLANK);
    assert_eq!(cell(&screen, 0, 1).ch(), '文');
    assert_eq!(cell(&screen, 0, 2).kind(), CellKind::Spacer);
    assert_eq!(cell(&screen, 0, 3), Cell::BLANK);
}

#[test]
fn zero_width_attaches_to_the_previous_cell() {
    let mut screen = screen(6, 2);
    print_str(&mut screen, "e\u{301}", AW);
    assert_eq!(screen.grid.rows()[0].zero_width(0), "\u{301}");

    let mut screen = self::screen(6, 2);
    print_str(&mut screen, "中\u{301}", AW);
    assert_eq!(screen.grid.rows()[0].zero_width(0), "\u{301}");

    let mut screen = self::screen(3, 2);
    print_str(&mut screen, "abc\u{301}", AW);
    assert_eq!(screen.grid.rows()[0].zero_width(2), "\u{301}");
    assert!(screen.cursor.pending_wrap);
}

// Ruling pending verification (Task 9): at column 0 a mark joins the previous row's last cell only after a soft wrap.
#[test]
fn zero_width_at_column_zero() {
    let mut screen = screen(5, 2);
    print_str(&mut screen, "\u{301}", AW);
    assert_eq!(screen.grid.rows()[0].zero_width(0), "");

    let mut screen = self::screen(5, 3);
    print_str(&mut screen, "abcdef", AW);
    screen.carriage_return();
    print_str(&mut screen, "\u{301}", AW);
    assert_eq!(screen.grid.rows()[0].zero_width(4), "\u{301}");

    let mut screen = self::screen(5, 3);
    print_str(&mut screen, "abcde", AW);
    screen.cursor.pending_wrap = false;
    screen.linefeed();
    screen.carriage_return();
    print_str(&mut screen, "\u{301}", AW);
    assert_eq!(screen.grid.rows()[0].zero_width(4), "");
}

#[test]
fn zero_width_marks_are_capped_per_cell() {
    let mut screen = screen(5, 1);
    print_str(&mut screen, "a", AW);
    for _ in 0..10_000 {
        attach_zero_width(&mut screen, '\u{301}');
    }
    assert_eq!(
        screen.grid.rows()[0].zero_width(0).chars().count(),
        crate::grid::MAX_ZERO_WIDTH_PER_CELL
    );
}

fn text_rows(screen: &Screen) -> (Vec<Row>, Vec<String>, (u16, u16, bool)) {
    let grid = &screen.grid;
    let rows = grid.rows().iter().map(clone_row).collect();
    let history = grid.history().iter().map(Row::text).collect();
    let cursor = (
        screen.cursor.row,
        screen.cursor.col,
        screen.cursor.pending_wrap,
    );
    (rows, history, cursor)
}

fn clone_row(row: &Row) -> Row {
    let mut copy = Row::new(row.len(), Cell::BLANK);
    copy.cells_mut().copy_from_slice(row.cells());
    copy.set_wraps(row.wraps());
    for col in 0..row.len() {
        for c in row.zero_width(col).chars() {
            copy.push_zero_width(col, c);
        }
    }
    copy
}

fn rows_equal(a: &[Row], b: &[Row]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.cells() == b.cells()
                && a.wraps() == b.wraps()
                && (0..a.len()).all(|col| a.zero_width(col) == b.zero_width(col))
        })
}

fn prepared(start: u16) -> Screen {
    let mut screen = screen(5, 3);
    print_str(&mut screen, "a中bc", NO_AW);
    screen.grid.row_mut(0).push_zero_width(3, '\u{301}');
    screen.cursor.col = start;
    screen.cursor.pending_wrap = false;
    screen
}

#[test]
fn print_ascii_matches_print_char_by_char() {
    let alphabet = b"abcdefghijkl";
    for autowrap in [true, false] {
        let opts = PrintOpts {
            autowrap,
            insert: false,
        };
        for start in 0..5 {
            for len in 0..=12 {
                let run = &alphabet[..len];
                let mut bulk = prepared(start);
                write_ascii(&mut bulk, run, opts);
                let mut single = prepared(start);
                for &byte in run {
                    write_char(&mut single, char::from(byte), Width::Narrow, opts);
                }
                let (bulk_rows, bulk_history, bulk_cursor) = text_rows(&bulk);
                let (single_rows, single_history, single_cursor) = text_rows(&single);
                let context = format!("autowrap {autowrap}, start {start}, len {len}");
                assert!(rows_equal(&bulk_rows, &single_rows), "{context}");
                assert_eq!(bulk_history, single_history, "{context}");
                assert_eq!(bulk_cursor, single_cursor, "{context}");
            }
        }
    }
}

#[test]
fn bulk_print_clears_marks_and_repairs_pairs_at_both_ends() {
    let mut screen = screen(6, 1);
    print_str(&mut screen, "中x中", AW);
    screen.grid.row_mut(0).push_zero_width(2, '\u{301}');
    screen.cursor.col = 1;
    screen.cursor.pending_wrap = false;
    write_ascii(&mut screen, b"ab", AW);
    let cells = &screen.grid.rows()[0].cells()[..5];
    assert_eq!(cells[0], Cell::BLANK);
    assert_eq!((cells[1].ch(), cells[2].ch()), ('a', 'b'));
    assert_eq!(
        (cells[3].kind(), cells[4].kind()),
        (CellKind::Wide, CellKind::Spacer)
    );
    assert_eq!(screen.grid.rows()[0].zero_width(2), "");
    assert!(!cells[2].has_extras());
}

#[test]
fn bulk_print_repairs_a_pair_split_at_the_right_end() {
    let mut screen = screen(6, 1);
    print_str(&mut screen, "ab中", AW);
    screen.cursor.col = 0;
    write_ascii(&mut screen, b"xyz", AW);
    assert_eq!(lines(&screen), ["xyz"]);
    assert_eq!(cell(&screen, 0, 3), Cell::BLANK);
    assert_eq!(cell(&screen, 0, 4), Cell::BLANK);
}

#[test]
fn one_column_terminal() {
    let mut screen = screen(1, 2);
    print_str(&mut screen, "中", AW);
    assert_eq!(at(&screen), (0, 0));
    assert_eq!(lines(&screen), ["", ""]);
    print_str(&mut screen, "ab", AW);
    assert_eq!(lines(&screen), ["a", "b"]);
    assert!(screen.grid.rows()[0].wraps());
}

#[test]
fn print_marks_only_touched_rows() {
    let mut screen = screen(5, 3);
    let mut rows = Vec::new();
    screen.grid.take_damage(&mut rows);
    rows.clear();
    screen.cursor.row = 1;
    print_str(&mut screen, "x", AW);
    assert!(!screen.grid.take_damage(&mut rows));
    assert_eq!(rows, [1]);
}
