//! Behavioural tests for the emulation wrapper.

use std::time::Instant;

use jetty_protocol::{RowBuilder, decode_row};

use crate::{EventBatch, RawRows, TermEvent, TermState, encode_rows};

pub(super) fn term() -> TermState {
    TermState::new(20, 5, 1000)
}

/// The events of feeding `s` as one batch.
pub(super) fn feed(t: &mut TermState, s: &str) -> Vec<TermEvent> {
    feed_at(t, s, Instant::now())
}

/// The events of feeding `s` as one batch at the instant `now`.
pub(super) fn feed_at(t: &mut TermState, s: &str, now: Instant) -> Vec<TermEvent> {
    fed(t, s.as_bytes(), now).events().to_vec()
}

/// The batch that feeding `b` at `now` fills: its events, its replies and its drop count.
pub(super) fn fed(t: &mut TermState, b: &[u8], now: Instant) -> EventBatch {
    let mut batch = EventBatch::new();
    t.feed(b, now, &mut batch);
    batch
}

/// Decoded screen text, one line per row, trailing blanks trimmed.
pub(super) fn screen_text(t: &TermState, cols: u16, rows: u16) -> String {
    let idx: Vec<u16> = (0..rows).collect();
    let mut raw = RawRows::new();
    t.snapshot_rows(&idx, &mut raw);
    let mut enc = Vec::new();
    encode_rows(&raw, &mut RowBuilder::new(), &mut enc);
    let mut out = String::new();
    let mut cells = Vec::new();
    for row in &enc {
        decode_row(row, cols, &mut cells);
        let line: String = cells
            .iter()
            .filter(|c| !c.wide_spacer)
            .map(|c| c.text.as_str())
            .collect();
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// The events of feeding the bytes `b` as one batch.
pub(super) fn feed_bytes(t: &mut TermState, b: &[u8]) -> Vec<TermEvent> {
    fed(t, b, Instant::now()).events().to_vec()
}

/// Viewport row `row` decoded into `cols` cells.
pub(super) fn decoded_row(t: &TermState, row: u16, cols: u16) -> Vec<jetty_protocol::DecodedCell> {
    let mut raw = RawRows::new();
    t.snapshot_rows(&[row], &mut raw);
    let mut enc = Vec::new();
    encode_rows(&raw, &mut RowBuilder::new(), &mut enc);
    let mut cells = Vec::new();
    decode_row(&enc[0], cols, &mut cells);
    cells
}

/// The reply bytes of feeding `s` as one batch, in the order of their queries.
pub(super) fn writes(t: &mut TermState, s: &str) -> Vec<u8> {
    fed(t, s.as_bytes(), Instant::now()).replies().to_vec()
}

/// A 10x4 terminal keeping 20 history lines, with `n` lines `line N` fed one feed each and the
/// cursor left on the empty last row.
pub(super) fn small_with_lines(n: usize) -> TermState {
    let mut t = TermState::new(10, 4, 20);
    for i in 0..n {
        feed(&mut t, &format!("line {i}\r\n"));
    }
    t
}

mod damage;
mod events;
mod input;
mod links;
mod query;
mod replies;
mod rows;
mod status;
