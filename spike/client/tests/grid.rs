use spike_client::grid::GridMirror;
use spike_proto::{Cell, Cursor, Rgb, Row, ServerMsg};

fn row(index: u16, text: &str) -> Row {
    Row {
        index,
        cells: text
            .chars()
            .map(|ch| Cell {
                ch,
                fg: Rgb(1, 1, 1),
                bg: Rgb(0, 0, 0),
                flags: 0,
            })
            .collect(),
    }
}

const CUR: Cursor = Cursor {
    row: 0,
    col: 0,
    visible: true,
};

fn snapshot() -> ServerMsg {
    ServerMsg::Snapshot {
        cols: 3,
        rows: 2,
        lines: vec![row(0, "abc"), row(1, "def")],
        cursor: CUR,
    }
}

fn text(cells: &[Cell]) -> String {
    cells.iter().map(|c| c.ch).collect()
}

#[test]
fn apply_snapshot_fills_grid() {
    let mut g = GridMirror::new();
    g.apply(&snapshot());
    assert_eq!((g.cols, g.rows), (3, 2));
    assert_eq!(text(g.row(1)), "def");
    assert_eq!(g.dirty_rows, vec![0, 1]);
}

#[test]
fn apply_update_replaces_only_changed_rows() {
    let mut g = GridMirror::new();
    g.apply(&snapshot());
    g.dirty_rows.clear();
    g.apply(&ServerMsg::Update {
        seq: 1,
        cols: 3,
        rows: 2,
        changed: vec![row(1, "xyz")],
        cursor: CUR,
        sent_at_us: 0,
    });
    assert_eq!(text(g.row(0)), "abc");
    assert_eq!(text(g.row(1)), "xyz");
    assert_eq!(g.dirty_rows.last(), Some(&1));
}

#[test]
fn apply_snapshot_with_new_size_reallocates() {
    let mut g = GridMirror::new();
    g.apply(&snapshot());
    let changed = (0..4).map(|i| row(i, "12345")).collect();
    g.apply(&ServerMsg::Update {
        seq: 1,
        cols: 5,
        rows: 4,
        changed,
        cursor: CUR,
        sent_at_us: 0,
    });
    assert_eq!(g.cells.len(), 20);
    assert_eq!(text(g.row(3)), "12345");
}

#[test]
fn exited_sets_flag() {
    let mut g = GridMirror::new();
    g.apply(&ServerMsg::Exited);
    assert!(g.exited);
}

#[test]
fn oversized_dimensions_are_clamped() {
    use spike_client::grid::MAX_DIM;
    let mut g = GridMirror::new();
    g.apply(&ServerMsg::Snapshot {
        cols: u16::MAX,
        rows: u16::MAX,
        lines: vec![],
        cursor: CUR,
    });
    assert_eq!((g.cols, g.rows), (MAX_DIM, MAX_DIM));
    assert_eq!(g.cells.len(), MAX_DIM as usize * MAX_DIM as usize);
}
