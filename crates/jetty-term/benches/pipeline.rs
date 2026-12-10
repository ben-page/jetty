//! Hot-path benches for the server side: parsing PTY output, building and encoding a screen
//! update, writing its frame, and extracting selection text.
//!
//! The `bare` parse arm is the `jetty-vt` engine alone, fed into a discarding sink; `term_state`
//! adds `jetty-term`'s policies on top.
//!
//! The parse payloads follow the vtebench scripts after the tty's ONLCR (`\n` becomes `\r\n`).
//! Setup stays outside the timed region; ids are compared across plans, so do not rename them.

#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::hint::black_box;
use std::io;
use std::time::{Duration, Instant};

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use jetty_protocol::{Pos, PosRange, RowBuilder, SearchQuery, ServerMsg, TermUpdate, write_msg};
use jetty_term::{Chunk, DamageKind, EventBatch, RawRows, Search, TermState, encode_rows};
use jetty_vt::{Config, Discard, Size, Terminal};

/// Payload size per parse case (about).
const PAYLOAD_BYTES: usize = 1 << 20;
const SCROLLBACK: usize = 10_000;

#[derive(Clone, Copy)]
enum Case {
    Scrolling,
    ScrollingFullscreen,
    DenseCells,
    Text,
}

impl Case {
    const ALL: [(Case, &'static str); 4] = [
        (Case::Scrolling, "scrolling"),
        (Case::ScrollingFullscreen, "scrolling_fullscreen"),
        (Case::DenseCells, "dense_cells"),
        (Case::Text, "text"),
    ];
}

/// About 1 MiB of terminal output for `case` on a `cols` x `rows` screen.
fn payload(case: Case, cols: u16, rows: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(PAYLOAD_BYTES + 64 * 1024);
    let (cols, rows) = (usize::from(cols), usize::from(rows));
    match case {
        Case::Scrolling => {
            while out.len() < PAYLOAD_BYTES {
                out.extend_from_slice(b"y\r\n");
            }
        }
        Case::ScrollingFullscreen => {
            while out.len() < PAYLOAD_BYTES {
                for letter in b'A'..=b'Z' {
                    out.extend(std::iter::repeat_n(letter, cols));
                    out.extend_from_slice(b"\r\n");
                }
            }
        }
        Case::DenseCells => {
            // The vtebench `dense_cells` script: per frame, `ESC[H` then every cell with a
            // 256-colour fg and bg plus bold, italic and underline, then the frame's letter
            // (A..Z). No newlines: the cursor wraps. The script's bg formula reaches 355 at
            // its extremes; it is kept verbatim.
            let mut offset = 0usize;
            while out.len() < PAYLOAD_BYTES {
                let letter = char::from(b'A' + u8::try_from(offset % 26).unwrap());
                out.extend_from_slice(b"\x1b[H");
                for line in 1..=rows {
                    for column in 1..=cols {
                        let index = line + column + offset;
                        let fg = index % 156 + 100;
                        let bg = 255 - index % 156 + 100;
                        out.extend_from_slice(
                            format!("\x1b[38;5;{fg};48;5;{bg};1;3;4m{letter}").as_bytes(),
                        );
                    }
                }
                offset += 1;
            }
        }
        Case::Text => {
            let mut line = 0usize;
            while out.len() < PAYLOAD_BYTES {
                out.extend((0..80).map(|i| b'a' + u8::try_from((line + i) % 26).unwrap()));
                out.extend_from_slice(b"\r\n");
                line += 1;
            }
        }
    }
    out
}

/// A bare `jetty-vt` terminal with the same screen and scrollback as `TermState`'s.
fn bare_term(cols: u16, rows: u16) -> Terminal {
    let mut config = Config::new(Size::new(cols, rows));
    config.scrollback = SCROLLBACK;
    Terminal::new(config)
}

fn parse(c: &mut Criterion) {
    let mut group = c.benchmark_group("parse");
    for (case, name) in Case::ALL {
        let bytes = payload(case, 103, 28);
        group.throughput(Throughput::Bytes(bytes.len() as u64));
        let mut term = bare_term(103, 28);
        let now = Instant::now();
        group.bench_function(format!("{name}/bare"), |b| {
            b.iter(|| term.feed(black_box(&bytes), now, &mut Discard));
        });
        let mut state = TermState::new(103, 28, SCROLLBACK);
        let mut events = EventBatch::new();
        group.bench_function(format!("{name}/term_state"), |b| {
            b.iter(|| {
                events.clear();
                state.feed(black_box(&bytes), now, &mut events);
            });
        });
    }
    group.finish();
}

/// A terminal of `cols` x `rows` with history and a screenful of mixed styles.
fn filled_state(cols: u16, rows: u16) -> TermState {
    let mut state = TermState::new(cols, rows, SCROLLBACK);
    let mut events = EventBatch::new();
    let now = Instant::now();
    state.feed(&b"\r\n".repeat(100), now, &mut events);
    state.feed(&payload(Case::DenseCells, cols, rows), now, &mut events);
    state
}

/// Full-damage update path: `take_damage`, `snapshot_rows`, `encode_rows`.
fn update(c: &mut Criterion) {
    let mut group = c.benchmark_group("update");
    for (cols, rows) in [(103u16, 28u16), (200, 50)] {
        let mut state = filled_state(cols, rows);
        let mut damage = Vec::new();
        let mut raw = RawRows::new();
        let mut builder = RowBuilder::new();
        let mut encoded = Vec::new();
        let mut up = true;
        group.bench_function(format!("full_{cols}x{rows}"), |b| {
            b.iter_custom(|iters| {
                let mut total = Duration::ZERO;
                for _ in 0..iters {
                    // Untimed: a viewport scroll makes the next damage Full.
                    state.scroll(if up { 1 } else { -1 });
                    up = !up;
                    let start = Instant::now();
                    let kind = state.take_damage(start, &mut damage);
                    state.snapshot_rows(&damage, &mut raw);
                    encoded.clear();
                    encode_rows(&raw, &mut builder, &mut encoded);
                    total += start.elapsed();
                    assert_eq!(kind, DamageKind::Full);
                    black_box(&encoded);
                }
                total
            });
        });
    }
    group.finish();
}

/// `write_msg` of a full 200x50 update into a sink.
fn frame(c: &mut Criterion) {
    let mut state = filled_state(200, 50);
    let mut damage = Vec::new();
    let mut raw = RawRows::new();
    let mut builder = RowBuilder::new();
    let mut encoded = Vec::new();
    state.take_damage(Instant::now(), &mut damage);
    state.snapshot_rows(&damage, &mut raw);
    encode_rows(&raw, &mut builder, &mut encoded);
    let mut update = TermUpdate::default();
    update.cols = 200;
    update.rows = 50;
    update.full = true;
    update.changed = encoded;
    update.cursor = state.cursor();
    let msg = ServerMsg::TermUpdate(update);
    let mut sink = io::sink();
    c.bench_function("frame/full_200x50", |b| {
        b.iter(|| write_msg(&mut sink, black_box(&msg)).unwrap());
    });
}

/// Selection text and search over a 10,000-line history at 200x50.
fn select(c: &mut Criterion) {
    let mut state = TermState::new(200, 50, SCROLLBACK);
    let mut events = EventBatch::new();
    let mut line: Vec<u8> = (0..199u8).map(|i| b'a' + i % 26).collect();
    line.extend_from_slice(b"\r\n");
    state.feed(&line.repeat(SCROLLBACK + 100), Instant::now(), &mut events);
    assert!(state.history() as usize >= SCROLLBACK);
    let mut starts = Vec::new();
    state.row_starts(&mut starts);
    let last = *starts.last().expect("a viewport row");
    let range = PosRange::new(state.oldest(), Pos::new(last.screen, last.line, u32::MAX));
    let mut group = c.benchmark_group("select");
    group.bench_function("text_between_10k_x_200", |b| {
        b.iter(|| {
            let mut out = String::new();
            let mut from = range.start;
            while let Ok(Chunk::More(next)) = state.text_chunk(
                PosRange::new(from, black_box(range.end)),
                false,
                512,
                &mut out,
            ) {
                from = next;
            }
            out
        });
    });
    // A pattern absent from every line, searched backward from the last viewport row in 512-row
    // chunks as `router/queries.rs` does, so every line of the history is visited.
    let query = SearchQuery::new(
        "needle".to_owned(),
        Pos::new(last.screen, last.line, u32::MAX),
    );
    let search = Search::new(&query).unwrap();
    group.bench_function("search_10k_x_200", |b| {
        b.iter(|| {
            let mut from = black_box(query.from);
            loop {
                match state.search_chunk(&search, from, 512).unwrap() {
                    Chunk::More(next) => from = next,
                    Chunk::Done(found) => break found,
                }
            }
        });
    });
    group.finish();
}

criterion_group!(benches, parse, update, frame, select);
criterion_main!(benches);
