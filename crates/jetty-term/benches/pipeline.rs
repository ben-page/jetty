//! Hot-path benches for the server side: parsing PTY output, building and encoding a screen
//! update, writing its frame, and extracting selection text.
//!
//! The parse payloads follow the vtebench scripts after the tty's ONLCR (`\n` becomes `\r\n`).
//! Setup stays outside the timed region; ids are compared across plans, so do not rename them.

#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::hint::black_box;
use std::io;
use std::time::{Duration, Instant};

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::Processor;
use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use jetty_protocol::{RowBuilder, ServerMsg, TermUpdate, write_msg};
use jetty_term::{DamageKind, RawRows, TermState, encode_rows};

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

/// A bare `Term` size: `alacritty_terminal`'s own is private to its tests.
struct Size(u16, u16);

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        usize::from(self.1)
    }
    fn screen_lines(&self) -> usize {
        usize::from(self.1)
    }
    fn columns(&self) -> usize {
        usize::from(self.0)
    }
}

fn parse(c: &mut Criterion) {
    let mut group = c.benchmark_group("parse");
    for (case, name) in Case::ALL {
        let bytes = payload(case, 103, 28);
        group.throughput(Throughput::Bytes(bytes.len() as u64));
        let config = Config {
            scrolling_history: SCROLLBACK,
            ..Config::default()
        };
        let mut term = Term::new(config, &Size(103, 28), VoidListener);
        let mut parser: Processor = Processor::new();
        group.bench_function(format!("{name}/bare"), |b| {
            b.iter(|| parser.advance(&mut term, black_box(&bytes)));
        });
        let mut state = TermState::new(103, 28, SCROLLBACK);
        let mut events = Vec::new();
        group.bench_function(format!("{name}/term_state"), |b| {
            b.iter(|| {
                events.clear();
                state.feed(black_box(&bytes), &mut events);
            });
        });
    }
    group.finish();
}

/// A terminal of `cols` x `rows` with history and a screenful of mixed styles.
fn filled_state(cols: u16, rows: u16) -> TermState {
    let mut state = TermState::new(cols, rows, SCROLLBACK);
    let mut events = Vec::new();
    state.feed(&b"\r\n".repeat(100), &mut events);
    state.feed(&payload(Case::DenseCells, cols, rows), &mut events);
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
                    let kind = state.take_damage(&mut damage);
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
    state.take_damage(&mut damage);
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

/// Selection text over a 10,000-line history at 200x50.
fn select(c: &mut Criterion) {
    let mut state = TermState::new(200, 50, SCROLLBACK);
    let mut events = Vec::new();
    let mut line: Vec<u8> = (0..199u8).map(|i| b'a' + i % 26).collect();
    line.extend_from_slice(b"\r\n");
    state.feed(&line.repeat(SCROLLBACK + 100), &mut events);
    assert!(state.history() as usize >= SCROLLBACK);
    let base = state.line_base();
    let oldest = base.scrolled - u64::from(state.history());
    let mut group = c.benchmark_group("select");
    group.bench_function("text_between_10k_x_200", |b| {
        b.iter(|| state.text_between(black_box((-10_000, 0)), (49, 199), false));
    });
    group.bench_function("text_between_abs_10k_x_200", |b| {
        b.iter(|| {
            state
                .text_between_abs(
                    base.epoch,
                    black_box((oldest, 0)),
                    (base.scrolled + 49, 199),
                    false,
                )
                .unwrap()
        });
    });
    group.finish();
}

criterion_group!(benches, parse, update, frame, select);
criterion_main!(benches);
