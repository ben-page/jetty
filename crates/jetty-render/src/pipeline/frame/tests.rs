use super::*;
use crate::grid::{CURSOR_SLOTS, PaneFocus, SLOTS_PER_CELL};
use jetty_protocol::flags;

const VP: [f32; 2] = [80.0, 48.0];

/// The cell at row-major index `i`, marking its row (the only way to write one).
fn cell_mut(g: &mut GridView, i: usize) -> &mut jetty_protocol::DecodedCell {
    let cols = usize::from(g.cols());
    &mut g.row_mut(u16::try_from(i / cols).unwrap())[i % cols]
}

fn palette() -> Palette {
    Palette::new(&jetty_config::ColorScheme::default())
}

/// What one frame's plan said, copied out of the borrow.
#[derive(Debug, PartialEq)]
struct Seen {
    full: bool,
    rows: Vec<u16>,
    cursor: bool,
    slots: u64,
    grow_to: Option<u64>,
}

/// Plans a frame at `epoch` and `viewport_px`, then records it as settled, as `prepare` does.
fn frame_at(fm: &mut FrameMemory, grid: &mut GridView, epoch: u64, viewport_px: [f32; 2]) -> Seen {
    let plan = fm
        .plan(grid, epoch, viewport_px, &palette())
        .expect("a drawable grid");
    let seen = Seen {
        full: plan.full,
        rows: plan.rows.to_vec(),
        cursor: plan.cursor.is_some(),
        slots: plan.slots,
        grow_to: plan.grow_to,
    };
    fm.settle(Some(epoch));
    seen
}

fn frame(fm: &mut FrameMemory, grid: &mut GridView) -> Seen {
    frame_at(fm, grid, 0, VP)
}

/// Rows rebuilt by a frame that is not expected to rebuild in full.
fn partial(fm: &mut FrameMemory, grid: &mut GridView) -> Vec<u16> {
    let seen = frame(fm, grid);
    assert!(!seen.full, "expected a partial frame, got {seen:?}");
    seen.rows
}

/// A memory that has drawn `grid` once, settled.
fn drawn(grid: &mut GridView) -> FrameMemory {
    let mut fm = FrameMemory::new();
    frame(&mut fm, grid);
    fm
}

fn sel(start: (u16, u16), end: (u16, u16)) -> SelRange {
    SelRange {
        start,
        end,
        block: false,
    }
}

fn slots_for(cols: u16, rows: u16) -> u64 {
    1 + u64::from(cols) * u64::from(rows) * SLOTS_PER_CELL as u64 + CURSOR_SLOTS as u64
}

#[test]
fn first_frame_rebuilds_every_row() {
    let mut g = GridView::new(4, 3);
    let mut fm = FrameMemory::new();
    let seen = frame(&mut fm, &mut g);
    let slots = slots_for(4, 3);
    assert_eq!(
        seen,
        Seen {
            full: true,
            rows: vec![0, 1, 2],
            cursor: true,
            slots,
            grow_to: Some(slots.next_power_of_two()),
        }
    );
    assert_eq!(g.dirty_rows(), [] as [u16; 0], "the plan drains dirty_rows");
}

#[test]
fn a_clean_frame_rebuilds_nothing() {
    let mut g = GridView::new(4, 3);
    let mut fm = drawn(&mut g);
    let seen = frame(&mut fm, &mut g);
    assert_eq!(
        seen,
        Seen {
            full: false,
            rows: vec![],
            cursor: false,
            slots: slots_for(4, 3),
            grow_to: None,
        }
    );
}

#[test]
fn a_new_epoch_dimension_or_viewport_rebuilds_all() {
    let mut g = GridView::new(4, 3);
    let mut fm = drawn(&mut g);

    let seen = frame_at(&mut fm, &mut g, 1, VP);
    assert!(seen.full, "new epoch");
    assert_eq!(seen.rows, [0, 1, 2]);
    assert!(seen.cursor, "a full rebuild rewrites the cursor");
    assert!(!frame_at(&mut fm, &mut g, 1, VP).full, "the epoch was seen");

    let seen = frame_at(&mut fm, &mut g, 1, [81.0, 48.0]);
    assert!(seen.full, "new viewport");
    assert_eq!(seen.rows, [0, 1, 2]);

    g.resize(4, 5);
    g.mark_clean();
    let seen = frame_at(&mut fm, &mut g, 1, [81.0, 48.0]);
    assert!(seen.full, "new dimensions, though no row was marked");
    assert_eq!(seen.rows, [0, 1, 2, 3, 4]);

    // A frame whose atlas never settled: the next one rebuilds in full at the same epoch.
    let plan = fm
        .plan(&mut g, 1, [81.0, 48.0], &palette())
        .expect("drawable");
    assert!(!plan.full);
    fm.settle(None);
    let seen = frame_at(&mut fm, &mut g, 1, [81.0, 48.0]);
    assert!(seen.full, "an unsettled frame forces a full rebuild");
}

#[test]
fn a_selection_change_marks_old_and_new_rows() {
    let mut g = GridView::new(10, 6);
    let mut fm = drawn(&mut g);

    g.selection = Some(sel((1, 4), (2, 3)));
    assert_eq!(partial(&mut fm, &mut g), [1, 2], "new selection");
    assert_eq!(partial(&mut fm, &mut g), [] as [u16; 0], "unchanged");

    g.selection = Some(sel((4, 0), (4, 9)));
    assert_eq!(partial(&mut fm, &mut g), [1, 2, 4], "old and new");

    g.selection = None;
    assert_eq!(partial(&mut fm, &mut g), [4], "cleared");

    // Adversarial: a selection ending below the last row is clamped to the grid.
    g.selection = Some(sel((4, 2), (40, 1)));
    assert_eq!(partial(&mut fm, &mut g), [4, 5]);
    // One wholly below the grid marks nothing of its own; the old one's rows still rebuild.
    g.selection = Some(sel((7, 0), (9, 0)));
    assert_eq!(partial(&mut fm, &mut g), [4, 5]);
    g.selection = Some(sel((7, 0), (8, 0)));
    assert_eq!(partial(&mut fm, &mut g), [] as [u16; 0]);
}

#[test]
fn a_search_change_marks_old_and_new_rows() {
    let mut g = GridView::new(10, 6);
    let mut fm = drawn(&mut g);

    g.search_current = Some(sel((3, 0), (3, 2)));
    g.search_matches
        .extend([sel((0, 1), (0, 2)), sel((5, 0), (5, 1))]);
    assert_eq!(partial(&mut fm, &mut g), [0, 3, 5], "new highlights");
    assert_eq!(partial(&mut fm, &mut g), [] as [u16; 0], "unchanged");

    // The current match moves to another match: both rows rebuild, and the old one's.
    g.search_current = Some(sel((5, 0), (5, 1)));
    g.search_matches.clear();
    g.search_matches
        .extend([sel((0, 1), (0, 2)), sel((3, 0), (3, 2))]);
    assert_eq!(partial(&mut fm, &mut g), [0, 3, 5]);

    g.search_current = None;
    g.search_matches.clear();
    assert_eq!(partial(&mut fm, &mut g), [0, 3, 5], "cleared");

    // Adversarial: a match ending below the last row is clamped.
    g.search_matches.push(sel((2, 0), (99, 0)));
    assert_eq!(partial(&mut fm, &mut g), [2, 3, 4, 5]);
}

#[test]
fn dirty_rows_are_sorted_unique_and_inside_the_grid() {
    let mut g = GridView::new(10, 6);
    let mut fm = drawn(&mut g);
    // Adversarial: duplicates, any order, and rows past the grid.
    g.dirty_rows_for_test()
        .extend([5, 2, 2, 99, 0, 5, u16::MAX, 6]);
    g.selection = Some(sel((2, 0), (3, 0)));
    assert_eq!(partial(&mut fm, &mut g), [0, 2, 3, 5]);
    assert_eq!(g.dirty_rows(), [] as [u16; 0], "the plan drains dirty_rows");
}

#[test]
fn growth_forces_a_full_rebuild() {
    let mut g = GridView::new(4, 3);
    let mut fm = drawn(&mut g);
    let slots = slots_for(4, 3);
    // The buffer is too small for the same grid, epoch and viewport (white box: the only other
    // way to grow is a resize, which forces a full rebuild by itself).
    fm.capacity = 1;
    let seen = frame(&mut fm, &mut g);
    assert!(seen.full);
    assert_eq!(seen.rows, [0, 1, 2]);
    assert_eq!(seen.grow_to, Some(slots.next_power_of_two()));
    assert!(frame(&mut fm, &mut g).grow_to.is_none(), "grown once");

    // A smaller grid rebuilds in full but keeps the buffer.
    g.resize(2, 2);
    let seen = frame(&mut fm, &mut g);
    assert!(seen.full);
    assert_eq!(seen.grow_to, None);
    assert_eq!(seen.slots, slots_for(2, 2));
}

#[test]
fn an_inconsistent_grid_draws_nothing_then_rebuilds_all() {
    // The state of `mismatched_grid_does_not_panic`: cells shorter than cols * rows.
    let mut g = GridView::new(4, 3);
    let mut fm = drawn(&mut g);
    g.cells_vec_for_test().truncate(5);
    g.dirty_rows_for_test().push(1);
    assert!(
        fm.plan(&mut g, 0, VP, &palette()).is_none(),
        "nothing is drawn"
    );
    assert_eq!(
        g.dirty_rows(),
        [] as [u16; 0],
        "dirty_rows are drained all the same"
    );
    g.cells_vec_for_test()
        .resize(12, jetty_protocol::DecodedCell::default());
    let seen = frame(&mut fm, &mut g);
    assert!(
        seen.full,
        "consistent again: a full rebuild at the same epoch"
    );
    assert_eq!(seen.rows, [0, 1, 2]);

    // Adversarial: a 0 by 0 grid, and a grid with no columns.
    let mut empty = GridView::new(0, 0);
    let mut fm = FrameMemory::new();
    assert!(fm.plan(&mut empty, 0, VP, &palette()).is_none());
    let mut no_cols = GridView::new(0, 3);
    assert!(fm.plan(&mut no_cols, 0, VP, &palette()).is_none());
    assert_eq!(no_cols.dirty_rows(), [] as [u16; 0]);
}

#[test]
fn the_cursor_is_rewritten_when_it_moves_or_its_cell_turns_wide() {
    let mut g = GridView::new(10, 6);
    let mut fm = drawn(&mut g);
    assert!(!frame(&mut fm, &mut g).cursor, "it did not move");

    g.cursor.col = 3;
    g.cursor.row = 2;
    assert!(frame(&mut fm, &mut g).cursor, "moved");
    assert!(!frame(&mut fm, &mut g).cursor, "still");

    cell_mut(&mut g, 2 * 10 + 3).style.flags |= flags::WIDE;
    assert!(frame(&mut fm, &mut g).cursor, "its cell turned wide");
    assert!(!frame(&mut fm, &mut g).cursor);

    g.cursor.visible = !g.cursor.visible;
    assert!(frame(&mut fm, &mut g).cursor, "shown or hidden");

    // A cursor outside the grid is remembered like any other, and is never wide.
    g.cursor.col = 50;
    assert!(frame(&mut fm, &mut g).cursor);
    assert!(!frame(&mut fm, &mut g).cursor);

    assert!(
        frame_at(&mut fm, &mut g, 9, VP).cursor,
        "a full rebuild rewrites it"
    );
}

#[test]
fn a_focus_change_rewrites_the_cursor_and_rebuilds_no_row() {
    let mut grid = GridView::new(4, 3);
    let mut fm = drawn(&mut grid);
    grid.focus = PaneFocus::Unfocused;
    let seen = frame(&mut fm, &mut grid);
    assert!(!seen.full && seen.rows.is_empty(), "{seen:?}");
    assert!(seen.cursor, "the hollow cursor is written");
    assert!(!frame(&mut fm, &mut grid).cursor, "then left alone");
    grid.focus = PaneFocus::Focused;
    assert!(frame(&mut fm, &mut grid).cursor, "and back");
}

#[test]
fn the_cursor_is_rewritten_when_its_cell_changes_colour() {
    let mut g = GridView::new(10, 6);
    g.cursor.col = 3;
    g.cursor.row = 2;
    g.cursor.visible = true;
    let at = 2 * 10 + 3;
    let mut fm = drawn(&mut g);
    assert!(!frame(&mut fm, &mut g).cursor, "nothing changed");

    // Inverse video turns on under a cursor that did not move.
    cell_mut(&mut g, at).style.flags |= flags::INVERSE;
    assert!(frame(&mut fm, &mut g).cursor, "inverse video");
    assert!(!frame(&mut fm, &mut g).cursor, "still");

    // A selection covers it, then lets go, with no dirty row marked by the caller.
    g.selection = Some(sel((2, 0), (2, 9)));
    assert!(frame(&mut fm, &mut g).cursor, "selected");
    assert!(!frame(&mut fm, &mut g).cursor);
    g.selection = Some(sel((2, 5), (2, 9)));
    assert!(frame(&mut fm, &mut g).cursor, "deselected");

    // A search match covers it: the current one, then another.
    g.selection = None;
    frame(&mut fm, &mut g);
    g.search_current = Some(sel((2, 3), (2, 3)));
    assert!(frame(&mut fm, &mut g).cursor, "current match");
    g.search_current = None;
    g.search_matches = vec![sel((2, 0), (2, 4))];
    assert!(frame(&mut fm, &mut g).cursor, "another match");
    assert!(!frame(&mut fm, &mut g).cursor);
    g.search_matches = vec![sel((3, 0), (3, 4))];
    assert!(frame(&mut fm, &mut g).cursor, "the match left the cell");

    // A cell of another colour elsewhere changes nothing for the cursor.
    cell_mut(&mut g, 0).style.flags |= flags::INVERSE;
    assert!(!frame(&mut fm, &mut g).cursor, "another cell");

    // The spacer half of a wide character reads the first half.
    g.cursor.col = 4;
    cell_mut(&mut g, at).style.flags |= flags::WIDE;
    cell_mut(&mut g, at + 1).wide_spacer = true;
    frame(&mut fm, &mut g);
    cell_mut(&mut g, at).style.flags ^= flags::INVERSE;
    assert!(
        frame(&mut fm, &mut g).cursor,
        "the first half changed colour"
    );

    // A hidden cursor, or one outside the grid, is not rewritten for a cell it is not on.
    g.cursor.visible = false;
    frame(&mut fm, &mut g);
    cell_mut(&mut g, at).style.flags ^= flags::INVERSE;
    assert!(!frame(&mut fm, &mut g).cursor, "hidden");
    g.cursor.visible = true;
    g.cursor.col = 50;
    frame(&mut fm, &mut g);
    g.selection = Some(sel((0, 0), (5, 9)));
    assert!(!frame(&mut fm, &mut g).cursor, "outside the grid");
}

#[test]
fn a_plan_never_settled_rebuilds_in_full() {
    let mut g = GridView::new(4, 3);
    let mut fm = drawn(&mut g);
    g.row_mut(1);
    let plan = fm.plan(&mut g, 0, VP, &palette()).expect("drawable");
    assert!(!plan.full);
    // The caller drops the plan: row 1 was never built and nothing settled.
    let seen = frame(&mut fm, &mut g);
    assert!(seen.full, "a missing settle forces a full rebuild");
    assert_eq!(seen.rows, [0, 1, 2]);
}

#[test]
fn only_a_frame_planned_since_the_last_check_and_not_settled_at_the_epoch_is_behind() {
    let mut g = GridView::new(4, 3);
    let mut fm = drawn(&mut g);
    assert!(!fm.take_behind(0), "settled at the epoch");
    assert!(!fm.take_behind(1), "not planned since the last check");

    // Planned and settled at 0, then the epoch moved on.
    frame(&mut fm, &mut g);
    assert!(fm.take_behind(1), "built before the epoch moved");

    // Planned, never settled.
    let _ = fm.plan(&mut g, 1, VP, &palette());
    assert!(fm.take_behind(1), "a plan without a settle");

    // A grid that draws nothing points at no rect.
    let mut empty = GridView::new(0, 0);
    assert!(fm.plan(&mut empty, 1, VP, &palette()).is_none());
    assert!(!fm.take_behind(1), "an empty grid is never behind");
}

#[test]
fn a_row_written_after_its_partial_rebuild_is_marked_again() {
    let mut g = GridView::new(4, 6);
    let mut fm = drawn(&mut g);
    g.row_mut(1);
    assert_eq!(partial(&mut fm, &mut g), [1], "first write");
    g.row_mut(1);
    assert_eq!(
        partial(&mut fm, &mut g),
        [1],
        "written again after the rebuild"
    );
}

fn link_on_rows(first: u16, last: u16) -> Vec<SelRange> {
    vec![SelRange {
        start: (first, 3),
        end: (last, 7),
        block: false,
    }]
}

/// The rows `mark_link_rows` marks, sorted, once each.
fn link_marked(last: &mut Option<(Vec<SelRange>, LinkLook)>, grid: &GridView) -> Vec<u16> {
    let mut dirty = Vec::new();
    mark_link_rows(last, grid.link.as_ref(), grid.rows(), &mut dirty);
    dirty.sort_unstable();
    dirty.dedup();
    dirty
}

#[test]
fn link_changes_mark_old_and_new_rows_dirty() {
    let mut grid = GridView::new(10, 8);
    let mut last = None;
    assert_eq!(
        link_marked(&mut last, &grid),
        [] as [u16; 0],
        "no link either way"
    );
    grid.link = Some((link_on_rows(2, 3), LinkLook::Hover));
    assert_eq!(link_marked(&mut last, &grid), [2, 3], "a new link");
    assert_eq!(link_marked(&mut last, &grid), [] as [u16; 0], "unchanged");
    grid.link = Some((link_on_rows(2, 3), LinkLook::Armed));
    assert_eq!(
        link_marked(&mut last, &grid),
        [2, 3],
        "armed: its rows again"
    );
    grid.link = Some((link_on_rows(5, 9), LinkLook::Armed));
    assert_eq!(
        link_marked(&mut last, &grid),
        [2, 3, 5, 6, 7],
        "old and new, within the grid"
    );
    grid.link = None;
    assert_eq!(
        link_marked(&mut last, &grid),
        [5, 6, 7],
        "gone: its old rows"
    );
    assert_eq!(last, None);
}
