use super::*;
use crate::selection::SelKind;
use jetty_protocol::{Color, EncodedRow, Run, ScreenView, flags};

fn row(index: u16, text: &str) -> EncodedRow {
    let mut run = Run::default();
    run.text = text.into();
    let mut r = EncodedRow::default();
    r.index = index;
    r.runs = vec![run];
    r
}

/// A row of `narrow` text followed by `wide` text in a `WIDE` run.
fn wide_row(index: u16, narrow: &str, wide: &str) -> EncodedRow {
    let mut r = row(index, narrow);
    let mut run = Run::default();
    run.text = wide.into();
    run.style.flags = flags::WIDE;
    r.runs.push(run);
    r
}

fn update(cols: u16, rows: u16, full: bool, changed: Vec<EncodedRow>) -> TermUpdate {
    let mut u = TermUpdate::default();
    u.term = TerminalId::from(1);
    u.cols = cols;
    u.rows = rows;
    u.full = full;
    u.changed = changed;
    u
}

fn text(v: &TermView, r: u16) -> String {
    let s: String = v.grid.row(r).iter().map(|c| c.text.as_str()).collect();
    s.trim_end().to_owned()
}

#[test]
fn full_update_sizes_the_grid_and_fills_it() {
    let mut v = TermView::default();
    let mut u = update(4, 2, true, vec![row(0, "ab"), row(1, "cd")]);
    u.cursor.row = 1;
    u.cursor.col = 2;
    u.cursor.visible = true;
    u.display_offset = 3;
    u.history = 10;
    u.modes.alt_screen = true;
    v.apply(&u);
    assert_eq!((v.grid.cols(), v.grid.rows()), (4, 2));
    assert!(v.grid.is_consistent());
    assert_eq!(text(&v, 0), "ab");
    assert_eq!(text(&v, 1), "cd");
    assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (1, 2));
    assert_eq!((v.display_offset, v.history), (3, 10));
    assert!(v.modes.alt_screen);
    let mut dirty = v.grid.dirty_rows().to_vec();
    dirty.sort_unstable();
    dirty.dedup();
    assert_eq!(dirty, vec![0, 1]);
}

#[test]
fn partial_update_rewrites_only_changed_rows() {
    let mut v = TermView::default();
    v.apply(&update(3, 3, true, vec![row(0, "aaa"), row(1, "bbb")]));
    v.grid.mark_clean();
    v.apply(&update(3, 3, false, vec![row(1, "x")]));
    assert_eq!(text(&v, 0), "aaa");
    assert_eq!(text(&v, 1), "x");
    assert_eq!(v.grid.dirty_rows(), [1]);
    assert!(v.grid.is_consistent());
}

/// Each non-empty cell's text buffer address.
fn buffers(v: &TermView) -> Vec<*const u8> {
    v.grid
        .cells()
        .iter()
        .filter(|c| c.text.capacity() > 0)
        .map(|c| c.text.as_ptr())
        .collect()
}

#[test]
fn same_size_full_update_reuses_cell_buffers() {
    // Alacritty reports Full damage on every scroll, so this is the
    // streaming-output path: it must not reallocate per cell.
    let mut v = TermView::default();
    v.apply(&update(3, 2, true, vec![row(0, "abc"), row(1, "def")]));
    v.apply(&update(3, 2, true, vec![row(0, "ghi"), row(1, "jkl")]));
    let before = buffers(&v);
    assert_eq!(before.len(), 6);
    v.grid.mark_clean();
    v.apply(&update(3, 2, true, vec![row(0, "xyz"), row(1, "uvw")]));
    assert_eq!(buffers(&v), before, "cell buffers were reallocated");
    assert_eq!(text(&v, 0), "xyz");
    assert_eq!(text(&v, 1), "uvw");
    let mut dirty = v.grid.dirty_rows().to_vec();
    dirty.sort_unstable();
    assert_eq!(dirty, vec![0, 1]);
}

#[test]
fn full_update_blanks_rows_it_does_not_carry() {
    let mut v = TermView::default();
    v.apply(&update(3, 2, true, vec![row(0, "abc"), row(1, "def")]));
    v.grid.mark_clean();
    v.apply(&update(3, 2, true, vec![row(0, "x")]));
    assert_eq!(text(&v, 0), "x");
    assert_eq!(text(&v, 1), "", "row 1 was not in the full update");
    let mut dirty = v.grid.dirty_rows().to_vec();
    dirty.sort_unstable();
    dirty.dedup();
    assert_eq!(dirty, vec![0, 1]);
}

#[test]
fn new_dimensions_replace_the_grid_even_without_full() {
    let mut v = TermView::default();
    v.apply(&update(3, 2, true, vec![row(0, "abc")]));
    v.apply(&update(5, 4, false, vec![row(3, "z")]));
    assert_eq!((v.grid.cols(), v.grid.rows()), (5, 4));
    assert!(v.grid.is_consistent());
    assert_eq!(text(&v, 0), "");
    assert_eq!(text(&v, 3), "z");
}

fn p(line: u64, offset: u32) -> Pos {
    Pos::new(ScreenView::Primary, line, offset)
}

fn sel(anchor: Pos, head: Pos, kind: SelKind) -> Selection {
    Selection {
        term: TerminalId::from(1),
        anchor,
        head,
        kind,
        word: None,
    }
}

fn starts() -> Vec<Pos> {
    vec![p(7, 0), p(7, 5), p(8, 0)]
}

/// A 5-column view of three rows holding `texts`, starting at `starts()`.
fn view_with(texts: &[&str]) -> TermView {
    let changed = texts
        .iter()
        .enumerate()
        .map(|(i, t)| row(u16::try_from(i).unwrap(), t))
        .collect();
    let mut u = update(5, 3, true, changed);
    u.row_starts = starts();
    let mut v = TermView::default();
    v.apply(&u);
    v
}

/// An update of the view's shape changing the given `(row, text)` pairs.
fn next(changed: &[(u16, &str)]) -> TermUpdate {
    let mut u = update(
        5,
        3,
        false,
        changed.iter().map(|&(r, t)| row(r, t)).collect(),
    );
    u.row_starts = starts();
    u
}

#[test]
fn pos_at_adds_the_column_to_the_row_start() {
    let v = view_with(&["abcde", "fghij", "klmno"]);
    assert_eq!(v.pos_at(1, 2), Some(p(7, 7)));
    assert_eq!(v.pos_at(2, 0), Some(p(8, 0)));
}

#[test]
fn pos_at_outside_the_grid_is_none() {
    let v = view_with(&["abcde", "fghij", "klmno"]);
    assert_eq!(v.pos_at(3, 0), None);
    assert_eq!(v.pos_at(0, 5), None);
}

#[test]
fn sel_range_maps_positions_to_cells() {
    let s = sel(p(7, 3), p(7, 7), SelKind::Cell);
    let got = sel_range(&s, &starts(), 5).unwrap();
    assert_eq!((got.start, got.end, got.block), ((0, 3), (1, 2), false));
    // A line selection covers whole rows of its logical line.
    let s = sel(p(7, 3), p(7, 3), SelKind::Line);
    let got = sel_range(&s, &starts(), 5).unwrap();
    assert_eq!((got.start, got.end), ((0, 0), (1, 4)));
}

#[test]
fn sel_range_clips_at_the_viewport() {
    let s = sel(p(2, 0), p(7, 1), SelKind::Cell);
    let got = sel_range(&s, &starts(), 5).unwrap();
    assert_eq!((got.start, got.end), ((0, 0), (0, 1)));
    let s = sel(p(8, 3), p(20, 0), SelKind::Cell);
    let got = sel_range(&s, &starts(), 5).unwrap();
    assert_eq!((got.start, got.end), ((2, 3), (2, 4)));
    assert!(sel_range(&sel(p(9, 0), p(9, 3), SelKind::Cell), &starts(), 5).is_none());
    assert!(sel_range(&sel(p(7, 1), p(7, 1), SelKind::Cell), &starts(), 5).is_none());
}

#[test]
fn a_word_loses_one_trailing_full_stop_colon_or_comma() {
    let span = |a, b| PosRange::new(p(8, a), p(8, b));
    for (text, end, want) in [
        ("x.rs.", 4, 3),
        ("ab:  ", 2, 1),
        ("ab,  ", 2, 1),
        // Only one.
        ("a..  ", 2, 1),
        // Not at the end.
        ("a:b.c", 4, 4),
    ] {
        let v = view_with(&["", "", text]);
        assert_eq!(
            v.trim_word_end(span(0, end), p(8, 0)),
            span(0, want),
            "{text}"
        );
    }
    let v = view_with(&["", "", "x.rs."]);
    // A click on the full stop itself keeps it.
    assert_eq!(v.trim_word_end(span(0, 4), p(8, 4)), span(0, 4));
    // A one-cell word is left alone.
    assert_eq!(v.trim_word_end(span(4, 4), p(8, 4)), span(4, 4));
    // An end the viewport does not show is left alone.
    let off = PosRange::new(p(8, 0), p(9, 2));
    assert_eq!(v.trim_word_end(off, p(8, 0)), off);
}

#[test]
fn sel_range_of_a_block_keeps_each_corners_column() {
    let s = sel(p(7, 3), p(8, 1), SelKind::Block);
    let got = sel_range(&s, &starts(), 5).unwrap();
    assert_eq!((got.start, got.end, got.block), ((0, 3), (2, 1), true));
    // A corner above the viewport keeps its column (offset 4 of a 5-wide
    // row), not the first column a stream would start at.
    let s = sel(p(2, 4), p(7, 6), SelKind::Block);
    let got = sel_range(&s, &starts(), 5).unwrap();
    assert_eq!((got.start, got.end, got.block), ((0, 4), (1, 1), true));
    // One below it keeps its column too (offset 7 is column 2).
    let s = sel(p(8, 3), p(20, 7), SelKind::Block);
    let got = sel_range(&s, &starts(), 5).unwrap();
    assert_eq!((got.start, got.end, got.block), ((2, 3), (2, 2), true));
    assert!(sel_range(&sel(p(7, 1), p(7, 1), SelKind::Block), &starts(), 5).is_none());
}

#[test]
fn sel_range_of_another_screen_is_none() {
    let alt = |line, offset| Pos::new(ScreenView::Alternate, line, offset);
    let s = sel(alt(7, 0), alt(8, 2), SelKind::Cell);
    assert!(sel_range(&s, &starts(), 5).is_none());
}

#[test]
fn selection_survives_output_that_scrolls() {
    let mut v = view_with(&["abcde", "fghij", "klmno"]);
    let s = sel(p(7, 6), p(8, 2), SelKind::Cell);
    // One line scrolled off: the rows now start one row later, text moved up.
    let mut u = next(&[(0, "fghij"), (1, "klmno"), (2, "pqrst")]);
    u.full = true;
    u.row_starts = vec![p(7, 5), p(8, 0), p(9, 0)];
    assert!(v.selection_survives(&s, &u));
}

#[test]
fn selection_survives_a_resize() {
    let mut v = view_with(&["abcde", "fghij", "klmno"]);
    let s = sel(p(7, 3), p(7, 7), SelKind::Cell);
    let mut u = update(
        10,
        3,
        true,
        vec![row(0, "abcdefghij"), row(1, "klmno"), row(2, "")],
    );
    u.row_starts = vec![p(7, 0), p(8, 0), p(9, 0)];
    assert!(v.selection_survives(&s, &u));
    // A height change reflows too: a row that keeps its start but holds
    // other text is not a program's edit.
    let mut u = update(5, 2, true, vec![row(0, "abcde"), row(1, "ZZZZZ")]);
    u.row_starts = vec![p(7, 0), p(7, 5)];
    assert!(v.selection_survives(&s, &u));
}

#[test]
fn a_selection_from_oldest_survives_the_update() {
    let mut v = view_with(&["abcde", "fghij", "klmno"]);
    v.oldest = p(7, 3);
    // A line selection floors its start to offset 0; the request clamps it.
    let s = sel(p(7, 3), p(8, 2), SelKind::Line);
    let mut u = next(&[]);
    u.oldest = p(7, 3);
    assert!(v.selection_survives(&s, &u));
    // The head before the anchor.
    let s = sel(p(8, 2), p(7, 3), SelKind::Line);
    assert!(v.selection_survives(&s, &u));
    // Eviction moved `oldest` on since the request: the text is gone.
    u.oldest = p(7, 5);
    assert!(!v.selection_survives(&s, &u));
    // Nothing evicted: oldest at offset 0.
    v.oldest = p(7, 0);
    u.oldest = p(7, 0);
    assert!(v.selection_survives(&sel(p(7, 0), p(8, 2), SelKind::Line), &u));
}

#[test]
fn a_selection_from_oldest_is_lost_on_a_screen_switch() {
    let mut v = view_with(&["abcde", "fghij", "klmno"]);
    v.oldest = p(7, 3);
    let s = sel(p(7, 3), p(8, 2), SelKind::Line);
    let mut u = next(&[]);
    u.row_starts = (0..3)
        .map(|i| Pos::new(ScreenView::Alternate, i, 0))
        .collect();
    u.oldest = Pos::new(ScreenView::Alternate, 0, 0);
    assert!(!v.selection_survives(&s, &u));
}

#[test]
fn selection_is_lost_when_its_text_is_evicted() {
    let mut v = view_with(&["abcde", "fghij", "klmno"]);
    let s = sel(p(7, 1), p(8, 2), SelKind::Cell);
    let mut u = next(&[]);
    u.oldest = p(8, 0);
    assert!(!v.selection_survives(&s, &u));
    u.oldest = p(7, 1);
    assert!(v.selection_survives(&s, &u));
}

#[test]
fn selection_is_lost_on_a_screen_switch() {
    let mut v = view_with(&["abcde", "fghij", "klmno"]);
    let s = sel(p(7, 1), p(8, 2), SelKind::Cell);
    let mut u = next(&[]);
    u.row_starts = (0..3)
        .map(|r| Pos::new(ScreenView::Alternate, r, 0))
        .collect();
    assert!(!v.selection_survives(&s, &u));
}

#[test]
fn selection_is_lost_when_a_live_row_changes_under_it() {
    let mut v = view_with(&["abcde", "fghij", "klmno"]);
    let s = sel(p(7, 1), p(7, 3), SelKind::Cell);
    assert!(!v.selection_survives(&s, &next(&[(0, "xbcde")])));
    // The same text is no change; a row outside the selection is fine.
    assert!(v.selection_survives(&s, &next(&[(0, "abcde")])));
    assert!(v.selection_survives(&s, &next(&[(2, "zzzzz")])));
}

#[test]
fn a_range_is_lost_when_a_live_row_changes_under_it() {
    let mut v = view_with(&["abcde", "fghij", "klmno"]);
    // "gh" on the second row (line 7 wraps onto it).
    let m = PosRange::new(p(7, 6), p(7, 7));
    assert!(!v.range_survives(m, &next(&[(1, "fXhij")])));
    assert!(v.range_survives(m, &next(&[(1, "fghij")])), "same text");
    assert!(v.range_survives(m, &next(&[(2, "zzzzz")])), "another row");
    // A one-cell range is a range, not a click.
    let one = PosRange::new(p(8, 1), p(8, 1));
    assert!(!v.range_survives(one, &next(&[(2, "kXmno")])));
    // Evicted, or on another screen.
    let mut u = next(&[]);
    u.oldest = p(7, 7);
    assert!(!v.range_survives(m, &u));
    let mut u = next(&[]);
    u.row_starts = (0..3)
        .map(|r| Pos::new(ScreenView::Alternate, r, 0))
        .collect();
    assert!(!v.range_survives(m, &u));
}

#[test]
fn history_rows_are_never_compared() {
    let mut v = view_with(&["abcde", "fghij", "klmno"]);
    let s = sel(p(7, 1), p(7, 3), SelKind::Cell);
    let mut u = next(&[(0, "xbcde")]);
    u.display_offset = 1;
    assert!(v.selection_survives(&s, &u));
}

#[test]
fn an_empty_selection_survives_output() {
    let mut v = view_with(&["abcde", "fghij", "klmno"]);
    let click = sel(p(7, 1), p(7, 1), SelKind::Cell);
    assert!(v.selection_survives(&click, &next(&[(0, "xxxxx")])));
    let mut u = next(&[]);
    u.oldest = p(9, 0);
    assert!(v.selection_survives(&click, &u));
}

#[test]
fn live_bottom_follows_live_updates_only() {
    let mut v = view_with(&["abcde", "fghij", "klmno"]);
    assert_eq!(v.live_bottom, Some(p(8, u32::MAX)));
    // Scrolled back: the live bottom stays where it was last seen.
    let mut u = next(&[]);
    u.display_offset = 4;
    u.row_starts = vec![p(3, 0), p(4, 0), p(5, 0)];
    v.apply(&u);
    assert_eq!(v.live_bottom, Some(p(8, u32::MAX)));
    // Back at the bottom, after more output.
    let mut u = next(&[]);
    u.row_starts = vec![p(9, 0), p(9, 5), p(10, 5)];
    v.apply(&u);
    assert_eq!(v.live_bottom, Some(p(10, u32::MAX)));
    // Never live yet: unknown.
    let mut v = TermView::default();
    let mut u = next(&[]);
    u.display_offset = 1;
    v.apply(&u);
    assert_eq!(v.live_bottom, None);
}

#[test]
fn range_cells_maps_one_cell_ranges_too() {
    let one = PosRange::new(p(7, 6), p(7, 6));
    let got = range_cells(one, &starts(), 5).unwrap();
    assert_eq!((got.start, got.end), ((1, 1), (1, 1)));
    // Above or below the viewport: nothing.
    assert!(range_cells(PosRange::new(p(2, 0), p(2, 3)), &starts(), 5).is_none());
    assert!(range_cells(PosRange::new(p(9, 0), p(9, 0)), &starts(), 5).is_none());
}

#[test]
fn cell_of_maps_wrapped_rows() {
    // Line 7 wraps onto a second row.
    let rows = vec![p(7, 0), p(7, 10), p(8, 0)];
    assert_eq!(cell_of(p(7, 12), &rows, 10), Some((1, 2)));
    assert_eq!(cell_of(p(8, 9), &rows, 10), Some((2, 9)));
    // Past its line's last row (a narrower width): that row's last cell.
    assert_eq!(cell_of(p(7, 25), &rows, 10), Some((1, 9)));
    // On the last row it may be a row below the viewport.
    assert_eq!(cell_of(p(8, 15), &rows, 10), None);
    // Above the viewport (the first row is mid-line) and below it.
    assert_eq!(cell_of(p(7, 5), &rows[1..], 10), None);
    assert_eq!(cell_of(p(9, 0), &rows, 10), None);
}

#[test]
fn a_range_past_its_lines_last_row_shows_where_the_cursor_does() {
    // Line 7 ends on row 1 (a resize narrowed it): offset 12 is past it.
    let past = p(7, 12);
    assert_eq!(cell_of(past, &starts(), 5), Some((1, 4)));
    let cells = |r: PosRange| range_cells(r, &starts(), 5).map(|c| (c.start, c.end));
    assert_eq!(cells(PosRange::new(past, past)), Some(((1, 4), (1, 4))));
    assert_eq!(
        cells(PosRange::new(past, p(8, 1))),
        Some(((1, 4), (2, 1))),
        "a range from there starts on that cell"
    );
    assert_eq!(cells(PosRange::new(p(7, 1), past)), Some(((0, 1), (1, 4))));
    // On the viewport's last row the line may go on below: not shown.
    assert_eq!(cells(PosRange::new(p(8, 9), p(8, 9))), None);
}

/// The cells and caret of `text` (with the IME's `active` range) laid out
/// at `col` on a row of `cols`.
fn laid(
    text: &str,
    active: Option<std::ops::Range<usize>>,
    col: u16,
    cols: u16,
) -> (Vec<PreeditCell>, u16) {
    let mut cells = Vec::new();
    let p = crate::ime::Preedit {
        text: text.into(),
        active,
    };
    let caret = crate::ime::layout(&p, col, cols, &mut cells);
    (cells, caret)
}

/// A 10 x 6 view, row r holding "rowr", the cursor at (2, 4), and the
/// cells of `text` laid out at the cursor.
fn overlay_view(text: &str) -> (TermView, Vec<PreeditCell>, u16) {
    let mut v = TermView::default();
    let rows = (0..6).map(|r| row(r, &format!("row{r}"))).collect();
    let mut u = update(10, 6, true, rows);
    u.cursor.row = 2;
    u.cursor.col = 4;
    u.cursor.visible = true;
    v.apply(&u);
    let (cells, caret) = laid(text, None, 4, 10);
    (v, cells, caret)
}

/// A partial update of the 10 x 6 view with its cursor at (`cur_row`, `cur_col`).
fn moved(changed: Vec<EncodedRow>, cur_row: u16, cur_col: u16) -> TermUpdate {
    let mut u = update(10, 6, false, changed);
    u.cursor.row = cur_row;
    u.cursor.col = cur_col;
    u.cursor.visible = true;
    u
}

/// The dirty rows, sorted (duplicates kept).
fn dirty(v: &TermView) -> Vec<u16> {
    let mut d = v.grid.dirty_rows().to_vec();
    d.sort_unstable();
    d
}

#[test]
fn overlay_survives_updates_and_restores_cells() {
    let (mut v, cells, caret) = overlay_view("测a");
    let original = v.grid.row(2).to_vec();
    v.set_preedit(Some((&cells, caret)));
    assert_eq!(text(&v, 2), "row2测a");
    let g = v.grid.row(2);
    assert_eq!(g[4].style.flags, flags::UNDERLINE | flags::WIDE);
    assert!(g[5].wide_spacer);
    assert_eq!(g[6].style.flags, flags::UNDERLINE);
    assert_eq!(
        (g[4].style.fg, g[4].style.bg),
        (Color::Default, Color::Default)
    );
    v.grid.mark_clean();
    v.apply(&moved(vec![row(5, "new5")], 2, 4));
    assert_eq!(text(&v, 2), "row2测a", "the preedit outlives an update");
    assert_eq!(text(&v, 5), "new5");
    assert_eq!(
        dirty(&v),
        vec![2, 5],
        "the overlay row is drawn again, and marked once"
    );
    v.grid.mark_clean();
    v.set_preedit(None);
    assert_eq!(v.grid.row(2), original.as_slice());
    assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (2, 4));
    assert_eq!(dirty(&v), vec![2]);
    // Removing it again changes nothing.
    v.grid.mark_clean();
    v.set_preedit(None);
    assert_eq!(v.grid.dirty_rows(), [] as [u16; 0]);
    assert_eq!(v.grid.row(2), original.as_slice());
}

#[test]
fn update_of_the_overlay_row_reapplies_on_the_new_cells() {
    let (mut v, cells, caret) = overlay_view("测a");
    v.set_preedit(Some((&cells, caret)));
    v.apply(&moved(vec![row(2, "abcdefghij")], 2, 4));
    assert_eq!(text(&v, 2), "abcd测ahij");
    assert_eq!(v.grid.cursor.col, caret);
    v.set_preedit(None);
    assert_eq!(text(&v, 2), "abcdefghij");
    assert!(v.grid.row(2).iter().all(|c| c.style == Style::default()));
}

#[test]
fn cursor_moves_to_the_caret_and_back() {
    let (mut v, cells, caret) = overlay_view("ab");
    v.grid.mark_clean();
    v.set_preedit(Some((&cells, caret)));
    assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (2, 6));
    assert!(v.grid.cursor.visible);
    assert_eq!(dirty(&v), vec![2]);
    // The program's cursor is untouched while the caret shows.
    assert_eq!((v.program_cursor.row, v.program_cursor.col), (2, 4));
    // A new preedit replaces the old one; the cursor restored is the real one.
    let (cells, caret) = laid("abc", Some(1..1), 4, 10);
    v.set_preedit(Some((&cells, caret)));
    assert_eq!(text(&v, 2), "row2abc");
    assert_eq!(v.grid.cursor.col, 5);
    v.set_preedit(None);
    assert_eq!(text(&v, 2), "row2");
    assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (2, 4));
}

#[test]
fn preedit_laid_out_at_the_shown_cursor_does_not_drift() {
    // A caller laying each new preedit out at the grid's cursor (the
    // caret of the one showing): the overlay still starts at the real
    // cursor, so only the cells' relative columns matter.
    let (mut v, cells, caret) = overlay_view("ab");
    v.set_preedit(Some((&cells, caret)));
    for typed in ["abc", "abcd"] {
        let (cells, caret) = laid(typed, None, v.grid.cursor.col, 10);
        v.set_preedit(Some((&cells, caret)));
        assert_eq!(text(&v, 2), format!("row2{typed}"));
    }
    assert_eq!(v.grid.cursor.col, 8);
    // `program_cursor` names the real cursor while the overlay is drawn.
    assert_eq!((v.program_cursor.row, v.program_cursor.col), (2, 4));
    let (cells, caret) = laid("xy", None, v.program_cursor.col, 10);
    v.set_preedit(Some((&cells, caret)));
    assert_eq!((text(&v, 2), v.grid.cursor.col), ("row2xy".to_owned(), 6));
    v.set_preedit(None);
    assert_eq!(v.program_cursor, v.grid.cursor);
}

#[test]
fn overlay_follows_the_cursor() {
    // Output moves the cursor mid-composition: the preedit moves with it.
    let (mut v, cells, caret) = overlay_view("ab");
    v.set_preedit(Some((&cells, caret)));
    v.apply(&moved(vec![row(3, "out")], 4, 0));
    assert_eq!(text(&v, 2), "row2");
    assert_eq!(text(&v, 3), "out");
    assert_eq!(text(&v, 4), "abw4");
    assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (4, 2));
    // Near the right edge it shifts left, as `layout` does.
    v.apply(&moved(vec![], 4, 9));
    assert_eq!(text(&v, 4), "row4    ab");
    assert_eq!(
        (v.grid.row(4)[8].text.as_str(), v.grid.cursor.col),
        ("a", 9)
    );
    v.set_preedit(None);
    assert_eq!(text(&v, 4), "row4");
    assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (4, 9));
}

#[test]
fn overlay_blanks_the_halves_of_wide_chars_it_cuts() {
    // "x测试" puts 测 in cols 1-2 and 试 in 3-4; a preedit at 2..4 cuts both.
    let mut v = TermView::default();
    let mut u = update(10, 1, true, vec![wide_row(0, "x", "测试")]);
    u.cursor.col = 2;
    v.apply(&u);
    let original = v.grid.row(0).to_vec();
    let (cells, caret) = laid("ab", None, 2, 10);
    v.set_preedit(Some((&cells, caret)));
    let g = v.grid.row(0);
    assert_eq!(text(&v, 0), "xab");
    // 测's base and 试's spacer are blank default cells.
    assert_eq!((g[1].text.as_str(), g[1].style), ("", Style::default()));
    assert_eq!((g[4].text.as_str(), g[4].wide_spacer), ("", false));
    assert_eq!((g[2].text.as_str(), g[3].text.as_str()), ("a", "b"));
    v.set_preedit(None);
    assert_eq!(v.grid.row(0), original.as_slice());
}

#[test]
fn selection_check_ignores_the_preedit() {
    // The overlay is display only: positions and the text the
    // selection and range checks compare are the real cells.
    let mut v = view_with(&["abcde", "fghij", "klmno"]);
    let starts_before = v.row_starts.clone();
    let (cells, caret) = laid("zz", None, 0, 5);
    v.set_preedit(Some((&cells, caret)));
    assert_eq!(text(&v, 0), "zzcde");
    assert_eq!(v.row_starts, starts_before);
    assert_eq!(v.pos_at(0, 1), Some(p(7, 1)));
    // Row 0 is under the preedit: its real text is still "abcde".
    let s = sel(p(7, 0), p(7, 3), SelKind::Cell);
    assert!(v.selection_survives(&s, &next(&[(0, "abcde")])));
    assert!(!v.selection_survives(&s, &next(&[(0, "zzcde")])));
    let m = PosRange::new(p(7, 0), p(7, 1));
    assert!(v.range_survives(m, &next(&[(0, "abcde")])));
    assert!(!v.range_survives(m, &next(&[(0, "zzcde")])));
}

#[test]
fn overlay_redraw_reuses_buffers() {
    // Streaming output while composing: drawing the preedit again allocates nothing.
    let (mut v, cells, caret) = overlay_view("测a");
    v.set_preedit(Some((&cells, caret)));
    v.apply(&moved(vec![row(5, "out1")], 2, 4));
    let before = buffers(&v);
    let saved = v.overlay.saved_buffers();
    assert_eq!(saved.len(), 3, "row2's padding under the preedit");
    v.apply(&moved(vec![row(5, "out2")], 2, 4));
    assert_eq!(buffers(&v), before, "cell buffers were reallocated");
    assert_eq!(
        v.overlay.saved_buffers(),
        saved,
        "saved buffers were reallocated"
    );
    assert_eq!(text(&v, 2), "row2测a");
}

#[test]
fn resize_drops_the_overlay() {
    let (mut v, cells, caret) = overlay_view("ab");
    v.set_preedit(Some((&cells, caret)));
    let mut u = update(12, 6, true, vec![row(2, "wider")]);
    u.cursor.row = 2;
    u.cursor.col = 1;
    v.apply(&u);
    assert_eq!(text(&v, 2), "wider");
    v.set_preedit(None);
    assert_eq!(text(&v, 2), "wider", "the old cells are not written back");
    assert_eq!((v.grid.cursor.row, v.grid.cursor.col), (2, 1));
}

#[test]
fn grid_fit_asks_for_the_middle_of_the_target_cell_count() {
    let cell = (9.0, 20.0);
    // 103 x 28 cells is 927 x 560 px; anything within the last cell fits.
    assert_eq!(grid_fit_delta((103, 28), (927.0, 560.0), cell), None);
    assert_eq!(grid_fit_delta((103, 28), (935.9, 579.9), cell), None);
    // Too big or too small: aim for 103.5 x 28.5 cells.
    let (dx, dy) = grid_fit_delta((103, 28), (1000.0, 600.0), cell).unwrap();
    assert!((dx - (931.5 - 1000.0)).abs() < 1e-3, "{dx}");
    assert!((dy - (570.0 - 600.0)).abs() < 1e-3, "{dy}");
    let (dx, dy) = grid_fit_delta((103, 28), (900.0, 500.0), cell).unwrap();
    assert!((dx - 31.5).abs() < 1e-3 && (dy - 70.0).abs() < 1e-3);
}

#[test]
fn resize_is_sent_once_per_change() {
    let mut r = ResizeTracker::default();
    let t = TerminalId::from(1);
    assert!(r.changed(t, (80, 24)));
    assert!(!r.changed(t, (80, 24)));
    assert!(r.changed(t, (100, 24)));
    assert!(r.changed(TerminalId::from(2), (100, 24)));
    r.retain(|x| x == TerminalId::from(2));
    assert!(r.changed(t, (100, 24)), "forgotten terminal resends");
}
