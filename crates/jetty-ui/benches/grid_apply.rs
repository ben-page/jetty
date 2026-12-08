//! Client-side grid apply benches: applying a `TermUpdate` to a `TermView`, with and without
//! a held selection (the session loop runs `selection_survives` first in that case).
//!
//! The 200x50 update is built with mixed styles; setup stays outside the timed region.

#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use jetty_protocol::{Color, Pos, RowBuilder, ScreenView, Style, TermUpdate, TerminalId, flags};
use jetty_ui::Selection;
use jetty_ui::term_view::TermView;

const COLS: u16 = 200;
const ROWS: u16 = 50;

/// The position of the first cell of logical line `line`.
fn line_start(line: u64) -> Pos {
    Pos::new(ScreenView::Primary, line, 0)
}

/// A full 200x50 update with mixed colours and attributes.
fn full_update() -> TermUpdate {
    let mut builder = RowBuilder::new();
    let mut changed = Vec::new();
    for row in 0..ROWS {
        for col in 0..COLS {
            let mut style = Style::default();
            match (usize::from(row) + usize::from(col) / 8) % 4 {
                0 => {}
                1 => style.fg = Color::Indexed(u8::try_from(col % 256).unwrap()),
                2 => {
                    style.fg = Color::Rgb(200, 120, 20);
                    style.bg = Color::Indexed(4);
                    style.flags = flags::BOLD;
                }
                _ => {
                    style.bg = Color::Rgb(10, 10, 60);
                    style.flags = flags::UNDERLINE;
                }
            }
            let letter = u8::try_from((usize::from(row) + usize::from(col)) % 26).unwrap();
            builder.push_cell(char::from(b'a' + letter), &[], style);
        }
        changed.push(builder.finish(row));
    }
    let mut u = TermUpdate::default();
    u.cols = COLS;
    u.rows = ROWS;
    u.full = true;
    u.changed = changed;
    u.row_starts = (0..ROWS).map(|row| line_start(u64::from(row))).collect();
    u
}

fn apply(c: &mut Criterion) {
    let full = full_update();
    let mut one = full.clone();
    one.full = false;
    one.changed = vec![full.changed[25].clone()];

    let mut group = c.benchmark_group("apply");
    let mut view = TermView::default();
    view.apply(&full);
    group.bench_function("full_200x50", |b| {
        b.iter(|| {
            view.grid.dirty_rows.clear();
            view.apply(black_box(&full));
        });
    });
    let mut view = TermView::default();
    view.apply(&full);
    group.bench_function("one_row_200x50", |b| {
        b.iter(|| {
            view.grid.dirty_rows.clear();
            view.apply(black_box(&one));
        });
    });

    // Ten lines on the live screen: every row is its own logical line here.
    let mut sel = Selection::new(TerminalId::from(1), line_start(20));
    sel.head = Pos::new(ScreenView::Primary, 29, u32::from(COLS - 1));
    let mut view = TermView::default();
    view.apply(&full);
    assert!(
        view.selection_survives(&sel, &full),
        "selection must survive an identical update"
    );
    group.bench_function("full_200x50_with_selection", |b| {
        b.iter(|| {
            let kept = view.selection_survives(black_box(&sel), black_box(&full));
            view.grid.dirty_rows.clear();
            view.apply(black_box(&full));
            kept
        });
    });
    group.finish();
}

criterion_group!(benches, apply);
criterion_main!(benches);
