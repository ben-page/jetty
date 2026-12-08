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
