//! `build_row` alone, on the CPU: the cells of `grid`'s mixed test row (letters, an arrow,
//! underline, italic, strike, box drawing, a coloured blank, a hidden cell, a wide cell), built
//! as `prepare` builds a dirty row, with ligatures off and on. It draws with the font bundled for
//! tests, so it reads no system font and needs no GPU. The atlas is warm after the first
//! iteration, as it is for a terminal on screen.

#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

#[path = "../tests/support/font.rs"]
mod font;
#[path = "../src/grid/mixed_row.rs"]
mod mixed_row;

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use jetty_config::FontSettings;
use jetty_render::RowBench;

fn build_row(c: &mut Criterion) {
    let cells = mixed_row::mixed_row();
    let mut group = c.benchmark_group("build_row");
    for (name, ligatures) in [("mixed_row", false), ("mixed_row_ligatures", true)] {
        let mut font = FontSettings::default();
        font.family = Some(font::TEST_FAMILY.to_owned());
        font.ligatures = ligatures;
        let mut bench = RowBench::with_font_db(font::test_font_db(), &font);
        let built = bench.build(&cells, 1);
        assert!(
            built > cells.len() && built.is_multiple_of(cells.len()),
            "the same slots for every cell, both layers: {built} for {} cells",
            cells.len()
        );
        group.bench_function(name, |b| {
            b.iter(|| black_box(bench.build(black_box(&cells), black_box(1))));
        });
    }
    group.finish();
}

criterion_group!(benches, build_row);
criterion_main!(benches);
