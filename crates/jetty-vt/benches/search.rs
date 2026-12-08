//! Search over a full scrollback: a literal found in the oldest row, and a regex that matches nothing.

#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::hint::black_box;
use std::time::Instant;

use criterion::{Criterion, criterion_group, criterion_main};
use jetty_vt::{CaseMode, Config, Direction, PatternKind, Search, SearchStep, Size, Terminal};

const LINES: usize = 10_050;
const SCROLLBACK: usize = 10_000;

/// A terminal whose scrollback is full; "line 00000" is its oldest held row.
fn full_scrollback() -> Terminal {
    let mut config = Config::new(Size::new(103, 50));
    config.scrollback = SCROLLBACK;
    let mut terminal = Terminal::new(config);
    let alphabet = "abcdefghijklmnopqrstuvwxyz".repeat(4);
    let text = (0..LINES)
        .map(|i| {
            let mut line = format!("line {i:05} ");
            line.push_str(&alphabet[..80 - line.len()]);
            line
        })
        .collect::<Vec<_>>()
        .join("\r\n");
    terminal.feed(text.as_bytes(), Instant::now(), &mut Vec::new());
    terminal
}

/// Searches from the bottom row's last cell until the search ends, returning how it ended.
fn run(terminal: &Terminal, search: &Search, direction: Direction) -> SearchStep {
    let size = terminal.size();
    let mut from = terminal
        .position_at(jetty_vt::Point {
            row: i64::from(size.rows()) - 1,
            col: size.cols() - 1,
        })
        .unwrap();
    loop {
        match terminal
            .search(search, from, direction, SCROLLBACK)
            .unwrap()
        {
            SearchStep::More(next) => from = next,
            done => return done,
        }
    }
}

fn bench(c: &mut Criterion) {
    let terminal = full_scrollback();
    let literal = Search::new("line 00000", PatternKind::Literal, CaseMode::Sensitive).unwrap();
    let regex = Search::new("z{3}q", PatternKind::Regex, CaseMode::Sensitive).unwrap();
    c.bench_function("search_full_scrollback_backward", |b| {
        b.iter(|| {
            let step = run(&terminal, black_box(&literal), Direction::Backward);
            assert!(matches!(step, SearchStep::Found(_)));
        });
    });
    c.bench_function("search_regex_no_match", |b| {
        b.iter(|| {
            let step = run(&terminal, black_box(&regex), Direction::Backward);
            assert_eq!(step, SearchStep::NotFound);
        });
    });
}

criterion_group!(benches, bench);
criterion_main!(benches);
