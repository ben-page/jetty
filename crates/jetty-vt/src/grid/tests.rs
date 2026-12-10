use super::*;

fn grid(cols: u16, rows: u16, scrollback: usize) -> Grid {
    Grid::new(Size::new(cols, rows), scrollback)
}

fn put(grid: &mut Grid, row: u16, col: usize, ch: char) {
    grid.row_mut(row).cells_mut()[col] = Cell::new(ch, StyleId::DEFAULT);
}

fn history_text(grid: &Grid) -> Vec<String> {
    grid.history().iter().map(Row::text).collect()
}

fn lines(grid: &Grid) -> Vec<String> {
    (0..grid.size().rows()).map(|row| grid.text(row)).collect()
}

#[test]
fn scroll_up_of_the_whole_grid_pushes_history() {
    let mut grid = grid(5, 2, 10);
    put(&mut grid, 0, 0, 'a');
    put(&mut grid, 1, 0, 'b');
    grid.scroll_up(0..=1, 1, Cell::BLANK);
    assert_eq!(lines(&grid), ["b", ""]);
    assert_eq!(history_text(&grid), ["a"]);
}

#[test]
fn scroll_up_in_a_region_rotates_without_history() {
    let mut grid = grid(5, 4, 10);
    for (row, ch) in (0..4).zip(['a', 'b', 'c', 'd']) {
        put(&mut grid, row, 0, ch);
    }
    grid.scroll_up(1..=2, 1, Cell::BLANK);
    assert_eq!(lines(&grid), ["a", "c", "", "d"]);
    assert!(grid.history().is_empty());
}

#[test]
fn scroll_down_in_a_region() {
    let mut grid = grid(5, 4, 10);
    for (row, ch) in (0..4).zip(['a', 'b', 'c', 'd']) {
        put(&mut grid, row, 0, ch);
    }
    grid.scroll_down(1..=3, 1, Cell::BLANK);
    assert_eq!(lines(&grid), ["a", "", "b", "c"]);
}

#[test]
fn scroll_clamps_to_the_region_and_blanks_with_the_given_cell() {
    let mut grid = grid(3, 2, 10);
    put(&mut grid, 0, 0, 'a');
    let blank = Cell::new(' ', StyleId(7));
    grid.scroll_up(0..=1, 9, blank);
    assert_eq!(lines(&grid), ["", ""]);
    assert_eq!(history_text(&grid), ["a", ""]);
    assert!(grid.rows()[1].cells().iter().all(|cell| *cell == blank));
}

#[test]
fn history_cap_recycles_rows() {
    let mut grid = grid(3, 1, 2);
    for ch in ['a', 'b', 'c'] {
        put(&mut grid, 0, 0, ch);
        grid.scroll_up(0..=0, 1, Cell::BLANK);
    }
    assert_eq!(history_text(&grid), ["b", "c"]);
    assert_eq!(grid.history().len(), 2);
}

#[test]
fn scrolling_without_scrollback_discards_rows() {
    let mut grid = grid(3, 2, 0);
    put(&mut grid, 0, 0, 'a');
    put(&mut grid, 1, 0, 'b');
    grid.scroll_up(0..=1, 1, Cell::BLANK);
    assert_eq!(lines(&grid), ["b", ""]);
    assert!(grid.history().is_empty());
}

#[test]
fn scrolling_marks_the_region_damaged() {
    let mut grid = grid(3, 4, 10);
    let mut rows = Vec::new();
    grid.take_damage(&mut rows);
    rows.clear();
    grid.scroll_down(1..=2, 1, Cell::BLANK);
    assert!(!grid.take_damage(&mut rows));
    assert_eq!(rows, [1, 2]);
}

#[test]
fn clear_wide_pair_blanks_the_other_half() {
    let mut grid = grid(5, 1, 0);
    let style = StyleId(3);
    let row = grid.row_mut(0).cells_mut();
    row[1] = Cell::new('中', style).with_kind(CellKind::Wide);
    row[2] = Cell::new(' ', style).with_kind(CellKind::Spacer);
    grid.clear_wide_pair(0, 2);
    assert_eq!(grid.rows()[0].cells()[1], Cell::new(' ', style));

    let row = grid.row_mut(0).cells_mut();
    row[1] = Cell::new('中', style).with_kind(CellKind::Wide);
    grid.clear_wide_pair(0, 1);
    assert_eq!(grid.rows()[0].cells()[2], Cell::new(' ', style));
}

#[test]
fn clear_wide_pair_ignores_other_cells() {
    let mut grid = grid(3, 1, 0);
    put(&mut grid, 0, 1, 'x');
    let before: Vec<Cell> = grid.rows()[0].cells().to_vec();
    for col in 0..3 {
        grid.clear_wide_pair(0, col);
    }
    assert_eq!(grid.rows()[0].cells(), before);
}

/// A region shift: `Grid::scroll_up` or `Grid::scroll_down`.
type Scroll = fn(&mut Grid, RangeInclusive<u16>, u16, Cell);

/// A region shift for [`row_moves_drop_wrap_flags_without_a_continuation`]: a 5-column grid of `text`, the move,
/// and the screen and wrapping rows after it.
struct RowMove {
    name: &'static str,
    text: &'static [&'static str],
    scroll: Scroll,
    region: RangeInclusive<u16>,
    n: u16,
    screen: &'static [&'static str],
    wraps: &'static [u16],
}

const UP: Scroll = Grid::scroll_up;
const DOWN: Scroll = Grid::scroll_down;

#[rustfmt::skip]
const ROW_MOVES: [RowMove; 13] = [
    RowMove { name: "RI drops the continuation of the region's last row",
        text: &["a", "bcdef+", "gh", "z"], scroll: DOWN, region: 0..=2, n: 1,
        screen: &["", "a", "bcdef", "z"], wraps: &[] },
    RowMove { name: "a pair across the top edge, scrolled up",
        text: &["abcde+", "fg", "x", "y"], scroll: UP, region: 1..=3, n: 1,
        screen: &["abcde", "x", "y", ""], wraps: &[] },
    RowMove { name: "a pair across the top edge, scrolled down",
        text: &["abcde+", "fg", "x", "y"], scroll: DOWN, region: 1..=3, n: 1,
        screen: &["abcde", "", "fg", "x"], wraps: &[] },
    RowMove { name: "a pair across the bottom edge, scrolled up",
        text: &["a", "bcdef+", "gh", "y"], scroll: UP, region: 0..=1, n: 1,
        screen: &["bcdef", "", "gh", "y"], wraps: &[] },
    RowMove { name: "a pair across the bottom edge, scrolled down",
        text: &["abcde+", "fghij+", "kl", "y"], scroll: DOWN, region: 0..=1, n: 1,
        screen: &["", "abcde", "kl", "y"], wraps: &[] },
    RowMove { name: "pairs inside the region keep their flags, scrolled up",
        text: &["abcde+", "fg", "hijkl+", "mn", "z"], scroll: UP, region: 0..=3, n: 1,
        screen: &["fg", "hijkl", "mn", "", "z"], wraps: &[1] },
    RowMove { name: "pairs inside the region keep their flags, scrolled down",
        text: &["abcde+", "fg", "hijkl+", "mn", "z"], scroll: DOWN, region: 0..=3, n: 1,
        screen: &["", "abcde", "fg", "hijkl", "z"], wraps: &[1] },
    RowMove { name: "IL at a pair's second row",
        text: &["abcde+", "fg", "x"], scroll: DOWN, region: 1..=2, n: 1,
        screen: &["abcde", "", "fg"], wraps: &[] },
    RowMove { name: "DL at a pair's second row",
        text: &["abcde+", "fg", "x"], scroll: UP, region: 1..=2, n: 1,
        screen: &["abcde", "x", ""], wraps: &[] },
    RowMove { name: "a count at the region's height, scrolled down",
        text: &["abcde+", "fghij+", "kl", "y"], scroll: DOWN, region: 1..=3, n: 3,
        screen: &["abcde", "", "", ""], wraps: &[] },
    RowMove { name: "a count above the region's height, scrolled up",
        text: &["abcde+", "fghij+", "kl", "y"], scroll: UP, region: 1..=2, n: 9,
        screen: &["abcde", "", "", "y"], wraps: &[] },
    RowMove { name: "the whole screen: the row moved up loses a flag with no row below it",
        text: &["a", "b", "cdefg+"], scroll: UP, region: 0..=2, n: 1,
        screen: &["b", "cdefg", ""], wraps: &[] },
    RowMove { name: "a leading spacer on a row that stops wrapping becomes a blank",
        text: &["a", "bcde>+", "中", "y"], scroll: DOWN, region: 0..=2, n: 1,
        screen: &["", "a", "bcde", "y"], wraps: &[] },
];

#[test]
fn row_moves_drop_wrap_flags_without_a_continuation() {
    use super::position::testing::{check_invariants, grid, history_text, screen_text, wrapped};

    for case in ROW_MOVES {
        let mut grid = grid(5, u16::try_from(case.text.len()).unwrap(), 0, case.text);
        (case.scroll)(&mut grid, case.region, case.n, Cell::BLANK);
        assert_eq!(screen_text(&grid), case.screen, "{}", case.name);
        assert_eq!(wrapped(&grid), case.wraps, "{}", case.name);
        check_invariants(&grid);
    }

    // A leading spacer on the row above the region, whose continuation leaves.
    let mut spacer = grid(5, 3, 0, &["bcde>+", "中", "x"]);
    spacer.scroll_up(1..=2, 1, Cell::BLANK);
    assert_eq!(wrapped(&spacer), Vec::<u16>::new());
    check_invariants(&spacer);

    // The whole screen with history: the rows that leave keep their flags, as does the row above live row 0.
    let mut held = grid(5, 3, 9, &["abcde+", "fghij+", "kl"]);
    held.scroll_up(0..=2, 2, Cell::BLANK);
    assert_eq!(history_text(&held), ["abcde", "fghij"]);
    assert!(held.history().iter().all(Row::wraps));
    assert_eq!(screen_text(&held), ["kl", "", ""]);
    check_invariants(&held);
}

#[test]
fn a_scroll_at_the_top_ends_the_history_rows_wrap() {
    use super::position::testing::{check_invariants, grid, history_text, screen_text};

    let held_starts = |grid: &Grid| -> Vec<LineOffset> {
        (0..grid.history().len())
            .map(|i| grid.history().row_start(i).unwrap())
            .collect()
    };
    // (name, the move, region): each replaces live row 0, which the newest history row wrapped onto.
    let moves: [(&str, Scroll, RangeInclusive<u16>); 3] = [
        (
            "scroll_down of the whole screen (RI at the top)",
            Grid::scroll_down,
            0..=2,
        ),
        (
            "scroll_down of a region at the top (IL on row 0)",
            Grid::scroll_down,
            0..=1,
        ),
        (
            "scroll_up of a region at the top above the last row",
            Grid::scroll_up,
            0..=1,
        ),
    ];
    for (name, scroll, region) in moves {
        let mut grid = grid(5, 3, 9, &["1", "abcde+", "fg", "x", "y"]);
        let starts = held_starts(&grid);
        let live = grid.history().live_start();
        scroll(&mut grid, region, 1, Cell::BLANK);
        assert_eq!(history_text(&grid), ["1", "abcde"], "{name}");
        assert!(!grid.history().get(1).unwrap().wraps(), "{name}");
        assert_eq!(
            held_starts(&grid),
            starts,
            "{name}: held rows keep their starts"
        );
        assert_eq!(
            grid.history().live_start(),
            LineOffset {
                line: live.line + 1,
                offset: 0
            },
            "{name}: live row 0 starts the next line"
        );
        check_invariants(&grid);
    }

    // A leading spacer on the newest history row becomes a blank when its line ends.
    let mut spacer = grid(5, 3, 9, &["a", "bcde>+", "中", "x", "y"]);
    spacer.scroll_down(0..=2, 1, Cell::BLANK);
    assert!(!spacer.history().get(1).unwrap().wraps());
    check_invariants(&spacer);

    // A scroll of the whole screen sends live row 0 to history after it: the continuation is kept.
    let mut whole = grid(5, 3, 9, &["1", "abcde+", "fg", "x", "y"]);
    whole.scroll_up(0..=2, 1, Cell::BLANK);
    assert_eq!(history_text(&whole), ["1", "abcde", "fg"]);
    assert!(whole.history().get(1).unwrap().wraps());
    assert_eq!(screen_text(&whole), ["x", "y", ""]);
    check_invariants(&whole);
}
