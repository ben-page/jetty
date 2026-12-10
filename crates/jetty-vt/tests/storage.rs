//! Storage behavior through the public API only.

use std::time::Instant;

use jetty_vt::{Color, DamageReport, DecMode, Point, Position, ScreenKind, Size, Terminal};

#[path = "support/common.rs"]
mod common;

use common::{feed, row_text, terminal, terminal_with_scrollback};

fn point(row: i64, col: u16) -> Point {
    Point { row, col }
}

#[test]
fn positions_survive_output_through_the_public_api() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"ab\r\ncd");
    let p = t.position_at(point(0, 1)).unwrap();
    feed(&mut t, b"\r\nef\r\ngh");
    assert_eq!(t.locate(p), Some(point(-2, 1)));
    assert_eq!(Position::new(p.screen(), p.line(), p.offset()), p);
}

#[test]
fn positions_count_cells_within_a_logical_line() {
    let mut t = terminal(5, 3);
    feed(&mut t, "abcdefgh\r\nxy".as_bytes());
    let p00 = t.position_at(point(0, 0)).unwrap();
    let p13 = t.position_at(point(1, 3)).unwrap();
    let p20 = t.position_at(point(2, 0)).unwrap();
    assert_eq!(p00.offset(), 0);
    assert_eq!(p13.line(), p00.line());
    assert_eq!(p13.offset(), 8);
    assert!(p20.line() > p00.line());
    assert_eq!(p20.offset(), 0);

    let mut wide = terminal(6, 1);
    feed(&mut wide, "中a".as_bytes());
    assert_eq!(wide.position_at(point(0, 2)).unwrap().offset(), 2);
}

#[test]
fn a_wrap_flag_cleared_on_a_live_row_renumbers_the_rows_below() {
    let mut t = terminal(5, 3);
    feed(&mut t, b"abcdefgh\r\nxy");
    let below = t.position_at(point(2, 0)).unwrap();
    assert_eq!(t.locate(below), Some(point(2, 0)));
    // Erase to the end of the wrapped row: it stops wrapping, so "fgh" starts a line of its own and every live
    // row below takes the next number. Live rows carry no line id, so the position now names the row above.
    feed(&mut t, b"\x1b[1;3H\x1b[K");
    assert_eq!(t.locate(below), Some(point(1, 0)));
}

#[test]
fn positions_outside_a_scroll_region_survive_scrolls_of_unwrapped_rows_inside_it() {
    // Checked in the re-triage of #41 (item 1). A soft-wrapped row leaving the region still renumbers the rows below
    // it, as the test above shows for a cleared wrap flag.
    let mut t = terminal(5, 4);
    feed(&mut t, b"\x1b[1;3ra\r\nb\r\nc\x1b[4;1HS");
    let status = t.position_at(point(3, 0)).unwrap();
    feed(&mut t, b"\x1b[3;1H\n\n\n");
    assert_eq!(t.locate(status), Some(point(3, 0)));
    assert_eq!(row_text(&t.grid().rows()[3]), "S");

    // A region whose top is below row 0.
    let mut t = terminal(5, 5);
    feed(&mut t, b"\x1b[2;4rT\r\nb\r\nc\r\nd\x1b[5;1HS");
    let above = t.position_at(point(0, 0)).unwrap();
    let below = t.position_at(point(4, 0)).unwrap();
    feed(&mut t, b"\x1b[4;1H\n");
    assert_eq!(t.locate(above), Some(point(0, 0)));
    assert_eq!(t.locate(below), Some(point(4, 0)));
}

#[test]
fn history_positions_at_the_cap_survive_a_forward_and_a_reverse_scroll_in_one_feed() {
    // Checked in the re-triage of #41 (item 2).
    let mut t = terminal_with_scrollback(5, 3, 2);
    feed(&mut t, b"1\r\n2\r\n3\r\n4\r\n5");
    let one = t.position_at(point(-2, 0)).unwrap();
    let two = t.position_at(point(-1, 0)).unwrap();
    feed(&mut t, b"\r\n6\x1b[H\x1bM");
    assert_eq!(history_text(&t), ["2", "3"]);
    assert_eq!(t.locate(one), None);
    assert_eq!(t.locate(two), Some(point(-2, 0)));
}

fn viewport_text(terminal: &Terminal, row: u16) -> Option<String> {
    terminal.viewport_row(row).map(row_text)
}

fn shown(terminal: &Terminal) -> Vec<Option<String>> {
    (0..terminal.size().rows())
        .map(|row| viewport_text(terminal, row))
        .collect()
}

fn history_text(terminal: &Terminal) -> Vec<String> {
    terminal.grid().history().iter().map(row_text).collect()
}

fn text(rows: &[&str]) -> Vec<Option<String>> {
    rows.iter().map(|row| Some((*row).to_owned())).collect()
}

fn damage(terminal: &mut Terminal) -> (DamageReport, Vec<u16>) {
    let mut rows = Vec::new();
    let report = terminal.take_damage(Instant::now(), &mut rows);
    (report, rows)
}

/// 5x2 fed `1\r\n2\r\n3\r\n4`: history "1", "2", screen "3", "4".
fn two_rows_of_history() -> Terminal {
    let mut t = terminal(5, 2);
    feed(&mut t, b"1\r\n2\r\n3\r\n4");
    t
}

#[test]
fn viewport_starts_at_the_bottom() {
    let t = two_rows_of_history();
    assert_eq!(t.viewport_offset(), 0);
    assert_eq!(shown(&t), text(&["3", "4"]));
}

#[test]
fn scroll_viewport_is_clamped() {
    let mut t = two_rows_of_history();
    for (delta, offset) in [(1, 1), (100, 2), (-1, 1), (i64::MIN, 0), (i64::MAX, 2)] {
        t.scroll_viewport(delta);
        assert_eq!(t.viewport_offset(), offset, "after scrolling {delta}");
    }
}

#[test]
fn viewport_rows_show_history_then_live() {
    let mut t = two_rows_of_history();
    t.scroll_viewport(1);
    assert_eq!(shown(&t), text(&["2", "3"]));
    assert!(t.viewport_row(2).is_none());
}

#[test]
fn viewport_stays_put_as_output_arrives() {
    let mut t = two_rows_of_history();
    t.scroll_viewport(1);
    feed(&mut t, b"\r\n5\r\n6");
    assert_eq!(t.viewport_offset(), 3);
    assert_eq!(shown(&t), text(&["2", "3"]));
}

#[test]
fn viewport_at_the_bottom_follows_output() {
    let mut t = two_rows_of_history();
    feed(&mut t, b"\r\n5");
    assert_eq!(t.viewport_offset(), 0);
    assert_eq!(shown(&t), text(&["4", "5"]));
}

#[test]
fn viewport_pins_to_the_oldest_row_when_its_text_is_evicted() {
    let mut t = terminal_with_scrollback(5, 2, 3);
    feed(&mut t, b"1\r\n2\r\n3\r\n4\r\n5");
    t.scroll_viewport(3);
    assert_eq!(shown(&t), text(&["1", "2"]));
    feed(&mut t, b"\r\n6");
    assert_eq!(t.viewport_offset(), 3);
    assert_eq!(shown(&t), text(&["2", "3"]));
}

#[test]
fn scroll_viewport_to_bottom_returns_to_live() {
    let mut t = two_rows_of_history();
    t.scroll_viewport(2);
    t.scroll_viewport_to_bottom();
    assert_eq!(t.viewport_offset(), 0);
    assert_eq!(viewport_text(&t, 0).as_deref(), Some("3"));
}

#[test]
fn viewport_damage_maps_live_rows() {
    let mut t = two_rows_of_history();
    let _ = damage(&mut t);
    t.scroll_viewport(1);
    let (report, rows) = damage(&mut t);
    assert!(report.full);
    assert_eq!(rows, [0, 1]);

    // Live row 1 is not on the screen at offset 1.
    feed(&mut t, b"\x08Z");
    let (report, rows) = damage(&mut t);
    assert!(!report.full);
    assert_eq!(rows, Vec::<u16>::new());

    // A 5x3 screen shows one more live row: the one that scrolled in is shifted by the offset.
    let mut t = terminal(5, 3);
    feed(&mut t, b"1\r\n2\r\n3\r\n4");
    t.scroll_viewport(1);
    let _ = damage(&mut t);
    feed(&mut t, b"\r\n");
    assert_eq!(shown(&t), text(&["1", "2", "3"]));
    let (report, rows) = damage(&mut t);
    assert!(!report.full);
    assert_eq!(rows, [2]);
}

#[test]
fn erase_display_pushes_and_keeps_the_cursor() {
    let mut t = terminal(5, 3);
    feed(&mut t, b"a\r\nb\r\nc\x1b[2J");
    let history = history_text(&t);
    assert_eq!(history, ["a", "b", "c"]);
    assert_eq!(shown(&t), text(&["", "", ""]));
    let cursor = t.cursor();
    assert_eq!((cursor.row, cursor.col), (2, 1));
}

#[test]
fn erase_display_clears_pending_wrap() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"abcde\x1b[2JX");
    assert_eq!(shown(&t), text(&["    X", ""]));
    let cursor = t.cursor();
    assert_eq!((cursor.row, cursor.col, cursor.pending_wrap), (0, 4, true));
    assert_eq!(t.grid().history().len(), 1);
    assert_eq!(history_text(&t), ["abcde"]);
}

#[test]
fn erase_display_with_scrollback_zero() {
    let mut t = terminal_with_scrollback(5, 2, 0);
    feed(&mut t, b"a\x1b[2J");
    assert_eq!(t.grid().history().len(), 0);
    assert_eq!(shown(&t), text(&["", ""]));
}

#[test]
fn erase_scrollback_clears_history_only() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"a\r\nb\r\nc\x1b[3J");
    assert_eq!(t.grid().history().len(), 0);
    assert_eq!(shown(&t), text(&["b", "c"]));
    let cursor = t.cursor();
    assert_eq!((cursor.row, cursor.col), (1, 1));
}

#[test]
fn erase_scrollback_returns_the_viewport_to_the_bottom() {
    let mut t = two_rows_of_history();
    t.scroll_viewport(1);
    feed(&mut t, b"\x1b[3J");
    assert_eq!(t.viewport_offset(), 0);
    feed(&mut t, b"\r\n5");
    assert_eq!(t.viewport_offset(), 0);
}

#[test]
fn erased_scrollback_positions_are_gone_and_never_reused() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"a\r\nb\r\nc");
    let p = t.position_at(point(-1, 0)).unwrap();
    feed(&mut t, b"\x1b[3J\r\nd\r\ne");
    let history = history_text(&t);
    assert_eq!(history, ["b", "c"]);
    assert_eq!(t.locate(p), None);
}

fn alt_flags(terminal: &Terminal) -> [bool; 3] {
    let modes = terminal.modes();
    [
        modes.dec(DecMode::AltScreen47),
        modes.dec(DecMode::AltScreen1047),
        modes.dec(DecMode::AltScreen1049),
    ]
}

#[test]
fn mode_1049_enters_a_cleared_alternate_screen() {
    let mut t = terminal(10, 2);
    feed(&mut t, b"ab\x1b[?1049h");
    assert_eq!(t.screen_kind(), ScreenKind::Alternate);
    assert_eq!(shown(&t), text(&["", ""]));
    let cursor = t.cursor();
    assert_eq!((cursor.row, cursor.col), (0, 2));
    assert_eq!(alt_flags(&t), [true; 3]);
}

#[test]
fn mode_1049_clears_on_every_entry() {
    let mut t = terminal(10, 2);
    feed(&mut t, b"\x1b[?1049hold\x1b[?1049l\x1b[?1049h");
    assert_eq!(shown(&t), text(&["", ""]));
}

#[test]
fn mode_1049_entered_twice_saves_in_the_alternate_screen_and_leaves_to_the_first_save() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"\x1b[2;3H\x1b[?1049h\x1b[3;5Hxy\x1b[?1049h");
    assert_eq!(t.screen_kind(), ScreenKind::Alternate);
    assert_eq!(shown(&t), text(&["", "", ""]));
    assert_eq!(alt_flags(&t), [true; 3]);
    feed(&mut t, b"\x1b[?1049l");
    assert_eq!(t.screen_kind(), ScreenKind::Primary);
    assert_eq!(alt_flags(&t), [false; 3]);
    let cursor = t.cursor();
    assert_eq!((cursor.row, cursor.col), (1, 2));
}

#[test]
fn mode_1048_keeps_the_alternate_flags_of_the_screen_in_use() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"\x1b[?1048h");
    assert_eq!(alt_flags(&t), [false; 3]);
    assert!(t.modes().dec(DecMode::SaveCursor1048));
    feed(&mut t, b"\x1b[?47h\x1b[?1048h");
    assert_eq!(alt_flags(&t), [true; 3]);
    feed(&mut t, b"\x1b[?1048l");
    assert_eq!(alt_flags(&t), [true; 3]);
    assert!(!t.modes().dec(DecMode::SaveCursor1048));
}

#[test]
fn mode_1049_leaves_primary_text_and_scrollback() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"a\r\nb\r\nc\x1b[?1049h1\r\n2\r\n3\x1b[?1049l");
    assert_eq!(t.screen_kind(), ScreenKind::Primary);
    assert_eq!(shown(&t), text(&["b", "c"]));
    assert_eq!(history_text(&t), ["a"]);
    assert_eq!(alt_flags(&t), [false; 3]);
}

#[test]
fn mode_47_switches_without_clearing() {
    let mut t = terminal(10, 2);
    feed(&mut t, b"\x1b[?47hold\x1b[?47lab\x1b[?47h");
    assert_eq!(t.screen_kind(), ScreenKind::Alternate);
    assert_eq!(shown(&t)[0].as_deref(), Some("old"));
    assert_eq!(t.cursor().col, 5);
}

#[test]
fn mode_1047_clears_on_exit_only() {
    let mut t = terminal(10, 2);
    feed(&mut t, b"\x1b[?47hX\x1b[?47l\x1b[?1047h");
    assert_eq!(shown(&t)[0].as_deref(), Some("X"));
    feed(&mut t, b"\x1b[?1047l\x1b[?47h");
    assert_eq!(shown(&t)[0].as_deref(), Some(""));
}

#[test]
fn leaving_through_another_mode_updates_every_flag() {
    let mut t = terminal(10, 2);
    feed(&mut t, b"\x1b[?1049h\x1b[?47l");
    assert_eq!(t.screen_kind(), ScreenKind::Primary);
    assert_eq!(alt_flags(&t), [false; 3]);
}

#[test]
fn switching_returns_the_viewport_to_the_bottom() {
    let mut t = two_rows_of_history();
    t.scroll_viewport(1);
    feed(&mut t, b"\x1b[?1049h");
    assert_eq!(t.viewport_offset(), 0);
}

#[test]
fn the_alternate_screen_scrolls_without_history() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"\x1b[?1049h1\r\n2\r\n3");
    assert_eq!(t.grid().history().len(), 0);
    assert_eq!(shown(&t), text(&["2", "3"]));
}

#[test]
fn erase_display_on_the_alternate_screen_leaves_primary_history_alone() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"x\x1b[?1049habc\x1b[2J\x1b[?1049l");
    assert_eq!(t.grid().history().len(), 0);
    assert_eq!(shown(&t), text(&["x", ""]));
}

#[test]
fn primary_positions_survive_an_alternate_visit() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"ab");
    let p = t.position_at(point(0, 1)).unwrap();
    feed(&mut t, b"\x1b[?1049h");
    assert_eq!(t.locate(p), None);
    feed(&mut t, b"xyz\x1b[?1049l");
    assert_eq!(t.locate(p), Some(point(0, 1)));
}

#[test]
fn alternate_positions_end_with_their_session() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"\x1b[?1049hab");
    let q = t.position_at(point(0, 1)).unwrap();
    assert_eq!(q.screen(), ScreenKind::Alternate);
    feed(&mut t, b"\x1b[?1049l\x1b[?1049h");
    assert_eq!(t.locate(q), None);
}

#[test]
fn resize_to_the_same_size_changes_nothing() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"ab");
    damage(&mut t);
    t.resize(Size::new(10, 3));
    assert_eq!(damage(&mut t), (DamageReport::default(), Vec::new()));
}

#[test]
fn resize_resets_origin_mode() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"\x1b[?6h");
    assert!(t.modes().dec(DecMode::Origin));
    t.resize(Size::new(12, 3));
    assert!(!t.modes().dec(DecMode::Origin));
}

#[test]
fn resize_applies_to_both_screens() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"a\r\nb\r\nc\x1b[?1049h");
    t.resize(Size::new(5, 3));
    assert_eq!(t.grid().size().rows(), 3);
    feed(&mut t, b"\x1b[?1049l");
    assert_eq!(shown(&t), text(&["a", "b", "c"]));
    assert_eq!(t.grid().history().len(), 0);
}

#[test]
fn resize_to_one_by_one_and_back() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"ab\r\ncd");
    t.resize(Size::new(1, 1));
    assert_eq!(shown(&t), text(&["d"]));
    assert_eq!(history_text(&t), ["a", "b", "c"]);
    let cursor = t.cursor();
    assert_eq!((cursor.row, cursor.col, cursor.pending_wrap), (0, 0, true));
    t.resize(Size::new(5, 2));
    assert_eq!(shown(&t), text(&["ab", "cd"]));
    assert_eq!(history_text(&t), Vec::<String>::new());
    let cursor = t.cursor();
    assert_eq!((cursor.row, cursor.col, cursor.pending_wrap), (1, 2, false));
}

#[test]
fn resize_on_the_alternate_screen_reflows_the_primary() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"abcdefgh\x1b[?1049h");
    t.resize(Size::new(10, 2));
    feed(&mut t, b"\x1b[?1049l");
    assert_eq!(shown(&t), text(&["abcdefgh", ""]));
}

#[test]
fn narrowing_rewraps_rows_erased_with_a_background_whatever_the_other_rows_hold() {
    // Checked in the re-triage of #114 (item 3), which rio-vt failed: it truncated the blue rows unless another row
    // forced a full reflow.
    for tail in ["abc", "abcdef"] {
        let mut t = terminal_with_scrollback(6, 3, 100);
        feed(
            &mut t,
            format!("\x1b[44m\x1b[2J\x1b[0m\x1b[3;1H{tail}").as_bytes(),
        );
        t.resize(Size::new(3, 3));
        assert_eq!(t.grid().history().len(), 3, "{tail}");
        let blue_rows = t.grid().history().iter().chain(&t.grid().rows()[..1]);
        for row in blue_rows {
            for cell in row.cells() {
                assert_eq!(t.styles().get(cell.style()).bg, Color::Indexed(4), "{tail}");
            }
        }
        assert_eq!(viewport_text(&t, 1).as_deref(), Some("abc"), "{tail}");
    }
}

#[test]
fn a_position_taken_before_ris_names_nothing_after() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"ab");
    let p = t.position_at(point(0, 1)).unwrap();
    feed(&mut t, b"\x1bcxy");
    assert_eq!(t.locate(p), None);
}

#[test]
fn viewport_follows_again_once_a_rows_grow_puts_its_top_on_the_live_screen() {
    let mut t = two_rows_of_history();
    t.scroll_viewport(1);
    t.resize(Size::new(5, 4));
    assert_eq!(t.viewport_offset(), 0);
    feed(&mut t, b"\r\n5\r\n6");
    assert_eq!(t.viewport_offset(), 0);
    assert_eq!(shown(&t), text(&["3", "4", "5", "6"]));
}

#[test]
fn returning_to_the_bottom_reports_every_row() {
    let mut t = two_rows_of_history();
    t.scroll_viewport(1);
    let _ = damage(&mut t);
    t.scroll_viewport_to_bottom();
    let (report, rows) = damage(&mut t);
    assert!(report.full);
    assert_eq!(rows, [0, 1]);
    assert_eq!(damage(&mut t), (DamageReport::default(), Vec::new()));
}

#[test]
fn evicting_the_top_text_of_a_scrolled_view_reports_every_row() {
    let mut t = terminal_with_scrollback(5, 2, 3);
    feed(&mut t, b"1\r\n2\r\n3\r\n4\r\n5");
    t.scroll_viewport(3);
    let _ = damage(&mut t);
    feed(&mut t, b"\r\n6");
    assert_eq!(shown(&t), text(&["2", "3"]));
    let (report, rows) = damage(&mut t);
    assert!(report.full);
    assert_eq!(rows, [0, 1]);
}

#[test]
fn rows_shrink_keeps_text_below_the_cursor() {
    let mut t = terminal(5, 4);
    feed(&mut t, b"a\r\nb\r\nc\r\nd\x1b[3;1H");
    t.resize(Size::new(5, 3));
    assert_eq!(shown(&t), text(&["b", "c", "d"]));
    assert_eq!(history_text(&t), ["a"]);
    assert_eq!((t.cursor().row, t.cursor().col), (1, 0));
}

#[test]
fn rows_shrink_trims_blank_rows_below_the_cursor_before_pushing() {
    let mut t = terminal(5, 5);
    feed(&mut t, b"a\r\nb\r\nc\x1b[2;1H");
    t.resize(Size::new(5, 3));
    assert_eq!(shown(&t), text(&["a", "b", "c"]));
    assert_eq!(history_text(&t), Vec::<String>::new());
    assert_eq!((t.cursor().row, t.cursor().col), (1, 0));
    t.resize(Size::new(5, 2));
    assert_eq!(shown(&t), text(&["b", "c"]));
    assert_eq!(history_text(&t), ["a"]);
    assert_eq!((t.cursor().row, t.cursor().col), (0, 0));
}

#[test]
fn rows_shrink_drops_text_below_only_when_nothing_is_left_to_push() {
    let mut t = terminal(5, 4);
    feed(&mut t, b"a\r\nb\r\nc\r\nd\x1b[2;1H");
    t.resize(Size::new(5, 2));
    assert_eq!(shown(&t), text(&["b", "c"]));
    assert_eq!(history_text(&t), ["a"]);
    assert_eq!((t.cursor().row, t.cursor().col), (0, 0));
}

#[test]
fn rows_shrink_then_grow_restores_the_screen() {
    let mut t = terminal(5, 4);
    feed(&mut t, b"a\r\nb\r\nc\r\nd\x1b[3;2H");
    t.resize(Size::new(5, 2));
    t.resize(Size::new(5, 4));
    assert_eq!(shown(&t), text(&["a", "b", "c", "d"]));
    assert_eq!(history_text(&t), Vec::<String>::new());
    assert_eq!((t.cursor().row, t.cursor().col), (2, 1));
}

#[test]
fn rows_shrink_moves_the_saved_cursor_with_its_row() {
    let mut t = terminal(5, 4);
    feed(&mut t, b"a\r\nb\r\nc\r\nd\x1b[4;1H\x1b7\x1b[3;1H");
    t.resize(Size::new(5, 3));
    feed(&mut t, b"\x1b8X");
    assert_eq!(shown(&t), text(&["b", "c", "X"]));
}

#[test]
fn rows_shrink_on_the_alternate_screen_trims_blank_rows_then_drops_top_rows() {
    let mut t = terminal(5, 4);
    feed(&mut t, b"p\x1b[?1049h\x1b[H1\r\n2\r\n3\x1b[2;1H");
    t.resize(Size::new(5, 3));
    assert_eq!(shown(&t), text(&["1", "2", "3"]));
    t.resize(Size::new(5, 2));
    assert_eq!(shown(&t), text(&["2", "3"]));
    assert_eq!((t.cursor().row, t.cursor().col), (0, 0));
    assert_eq!(history_text(&t), Vec::<String>::new());
    feed(&mut t, b"\x1b[?1049l");
    assert_eq!(history_text(&t), Vec::<String>::new());
    assert_eq!(shown(&t), text(&["p", ""]));
}
