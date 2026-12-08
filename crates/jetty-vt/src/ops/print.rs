//! The print path: characters into cells, with wide characters, autowrap and zero-width marks.

use super::edit::make_room;
use crate::grid::{Cell, CellKind};
use crate::state::Screen;
use crate::width::Width;

/// The modes that shape how a character is written.
#[derive(Clone, Copy, Debug)]
struct PrintOpts {
    /// DECAWM: past the last column the text continues on the next row.
    autowrap: bool,
    /// IRM: characters push the rest of the row right instead of overwriting.
    insert: bool,
}

/// Writes `c` at the cursor, `width` columns wide, and advances. A zero-width `c` attaches to the previous cell
/// instead.
fn write_char(screen: &mut Screen, c: char, width: Width, opts: PrintOpts) {
    let span = match width {
        Width::Zero => return attach_zero_width(screen, c),
        Width::Narrow => 1,
        Width::Wide => 2,
    };
    let cols = screen.grid.size().cols();
    if span > cols {
        return;
    }
    settle_pending_wrap(screen, opts);
    if span == 2 && screen.cursor.col + 1 == cols {
        if opts.autowrap {
            leave_leading_spacer(screen);
            screen.wrap_line();
        } else {
            screen.cursor.col = cols - 2;
        }
    }
    let (row, col) = (screen.cursor.row, screen.cursor.col);
    if opts.insert {
        make_room(screen, span);
    }
    screen.grid.clear_wide_pair(row, col);
    screen.grid.clear_wide_pair(row, col + span - 1);
    let pen = screen.cursor.pen;
    let cells = screen.grid.row_mut(row);
    if span == 2 {
        cells.fill(
            usize::from(col)..usize::from(col) + 1,
            Cell::new(c, pen).with_kind(CellKind::Wide),
        );
        cells.fill(
            usize::from(col) + 1..usize::from(col) + 2,
            Cell::new(' ', pen).with_kind(CellKind::Spacer),
        );
    } else {
        cells.fill(usize::from(col)..usize::from(col) + 1, Cell::new(c, pen));
    }
    advance(screen, span, opts);
}

/// Writes a run of printable ASCII, with the result of calling [`write_char`] for each byte. The caller
/// guarantees GL is ASCII and insert mode is off.
fn write_ascii(screen: &mut Screen, run: &[u8], opts: PrintOpts) {
    let cols = screen.grid.size().cols();
    let mut rest = run;
    while !rest.is_empty() {
        settle_pending_wrap(screen, opts);
        let (row, col) = (screen.cursor.row, screen.cursor.col);
        let room = cols - col;
        let take = u16::try_from(rest.len()).map_or(room, |len| len.min(room));
        let (chunk, tail) = rest.split_at(usize::from(take));
        // Without autowrap only the last byte survives past the right edge.
        rest = if opts.autowrap || tail.is_empty() {
            tail
        } else {
            &tail[tail.len() - 1..]
        };

        screen.grid.clear_wide_pair(row, col);
        screen.grid.clear_wide_pair(row, col + take - 1);
        let pen = screen.cursor.pen;
        let first = usize::from(col);
        let cells = screen.grid.row_mut(row);
        cells.clear_zero_width(first..first + chunk.len());
        for (cell, &byte) in cells.cells_mut()[first..].iter_mut().zip(chunk) {
            *cell = Cell::new(char::from(byte), pen);
        }
        advance(screen, take, opts);
    }
}

/// Attaches the zero-width `c` to the cell before the cursor: the cursor's own cell while a wrap is pending, the
/// head of a wide character when that cell is its spacer, and at column 0 the last character of a row that
/// wraps into this one. Anywhere else it is dropped.
fn attach_zero_width(screen: &mut Screen, c: char) {
    let Some((row, col)) = mark_target(screen) else {
        return;
    };
    screen.grid.row_mut(row).push_zero_width(col, c);
}

fn mark_target(screen: &Screen) -> Option<(u16, usize)> {
    let cursor = screen.cursor;
    let (row, col) = if cursor.pending_wrap {
        (cursor.row, usize::from(cursor.col))
    } else if cursor.col > 0 {
        (cursor.row, usize::from(cursor.col) - 1)
    } else {
        let above = screen
            .grid
            .rows()
            .get(usize::from(cursor.row.checked_sub(1)?))?;
        let col = above.cells().iter().rposition(|cell| !cell.is_spacer())?;
        return above.wraps().then_some((cursor.row - 1, col));
    };
    let cells = screen.grid.rows()[usize::from(row)].cells();
    match cells[col].kind() {
        CellKind::Spacer => col.checked_sub(1).map(|head| (row, head)),
        _ => Some((row, col)),
    }
}

/// Starts the next row first when the last print left a wrap pending and autowrap still wants it.
fn settle_pending_wrap(screen: &mut Screen, opts: PrintOpts) {
    if screen.cursor.pending_wrap {
        if opts.autowrap {
            screen.wrap_line();
        } else {
            screen.cursor.pending_wrap = false;
        }
    }
}

/// Marks the last column as the empty end of a row whose wide character moved to the next.
fn leave_leading_spacer(screen: &mut Screen) {
    let (row, col) = (screen.cursor.row, screen.cursor.col);
    screen.grid.clear_wide_pair(row, col);
    let spacer = Cell::new(' ', screen.cursor.erase).with_kind(CellKind::LeadingSpacer);
    let col = usize::from(col);
    screen.grid.row_mut(row).fill(col..col + 1, spacer);
}

/// Moves the cursor past `span` written columns; past the last column it stays there, wrap pending if autowrap.
fn advance(screen: &mut Screen, span: u16, opts: PrintOpts) {
    let last = screen.grid.size().cols() - 1;
    let next = screen.cursor.col + span;
    if next > last {
        screen.cursor.col = last;
        screen.cursor.pending_wrap = opts.autowrap;
    } else {
        screen.cursor.col = next;
    }
}

#[cfg(test)]
mod tests {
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
}
