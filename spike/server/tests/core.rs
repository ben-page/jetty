use spike_proto::{Cursor, Rgb, Row, ServerMsg, flags};
use spike_server::core::TermCore;

fn update_rows(msg: ServerMsg) -> (u16, u16, Vec<Row>, Cursor) {
    match msg {
        ServerMsg::Update {
            cols,
            rows,
            changed,
            cursor,
            ..
        } => (cols, rows, changed, cursor),
        other => panic!("expected Update, got {other:?}"),
    }
}

fn text(row: &Row) -> String {
    row.cells.iter().map(|c| c.ch).collect()
}

#[test]
fn feed_text_appears_in_update() {
    let mut core = TermCore::new(20, 5);
    core.feed(b"hello");
    let (_, _, changed, cursor) = update_rows(core.take_update(1).expect("update"));
    let row0 = changed
        .iter()
        .find(|r| r.index == 0)
        .expect("row 0 changed");
    assert!(text(row0).starts_with("hello"));
    assert_eq!(
        cursor,
        Cursor {
            row: 0,
            col: 5,
            visible: true
        }
    );
}

#[test]
fn no_change_returns_none() {
    let mut core = TermCore::new(20, 5);
    core.feed(b"hello");
    assert!(core.take_update(1).is_some());
    assert!(core.take_update(2).is_none());
}

#[test]
fn color_sgr_resolves_to_rgb() {
    let mut core = TermCore::new(20, 5);
    core.feed(b"\x1b[31mR");
    let (_, _, changed, _) = update_rows(core.take_update(1).unwrap());
    let cell = &changed.iter().find(|r| r.index == 0).unwrap().cells[0];
    assert_eq!(cell.ch, 'R');
    assert_ne!(cell.fg, Rgb(0xd8, 0xd8, 0xd8));
}

#[test]
fn wide_char_marks_spacer() {
    let mut core = TermCore::new(20, 5);
    core.feed("日".as_bytes());
    let (_, _, changed, _) = update_rows(core.take_update(1).unwrap());
    let cells = &changed.iter().find(|r| r.index == 0).unwrap().cells;
    assert_eq!(cells[0].ch, '日');
    assert_ne!(cells[0].flags & flags::WIDE, 0);
    assert_ne!(cells[1].flags & flags::WIDE_SPACER, 0);
}

#[test]
fn resize_then_feed_reports_new_dimensions() {
    let mut core = TermCore::new(20, 5);
    for _ in 0..100 {
        core.feed(b"x\r\n");
    }
    core.resize(40, 10);
    core.feed(b"y");
    let (cols, rows, changed, _) = update_rows(core.take_update(1).unwrap());
    assert_eq!((cols, rows), (40, 10));
    assert!(!changed.is_empty());
    assert!(changed.iter().all(|r| r.cells.len() == 40));
}

#[test]
fn snapshot_has_all_rows() {
    let mut core = TermCore::new(20, 5);
    match core.snapshot() {
        ServerMsg::Snapshot {
            cols, rows, lines, ..
        } => {
            assert_eq!((cols, rows), (20, 5));
            assert_eq!(lines.len(), 5);
            assert!(lines.iter().all(|r| r.cells.len() == 20));
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }
}
