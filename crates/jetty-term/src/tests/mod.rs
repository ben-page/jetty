//! Behavioural tests for the emulation wrapper.

use jetty_protocol::{RowBuilder, decode_row};

use crate::{RawRows, TermEvent, TermState, encode_rows};

pub(super) fn term() -> TermState {
    TermState::new(20, 5, 1000)
}

pub(super) fn feed(t: &mut TermState, s: &str) -> Vec<TermEvent> {
    let mut ev = Vec::new();
    t.feed(s.as_bytes(), &mut ev);
    ev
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

pub(super) fn feed_bytes(t: &mut TermState, b: &[u8]) -> Vec<TermEvent> {
    let mut ev = Vec::new();
    t.feed(b, &mut ev);
    ev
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

pub(super) fn writes(ev: &[TermEvent]) -> Vec<Vec<u8>> {
    ev.iter()
        .filter_map(|e| match e {
            TermEvent::PtyWrite(b) => Some(b.clone()),
            _ => None,
        })
        .collect()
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

/// Every line of `t` from the oldest held to the bottom of the screen, as `(absolute line, text)`.
pub(super) fn all_texts(t: &TermState, rows: u16) -> Vec<(u64, Option<String>)> {
    let base = t.line_base();
    let oldest = base.scrolled - u64::from(t.history());
    (oldest..base.scrolled + u64::from(rows))
        .map(|abs| {
            (
                abs,
                t.text_between_abs(base.epoch, (abs, 0), (abs, 9), false),
            )
        })
        .collect()
}

mod damage;
mod events;
mod input;
mod lines;
mod lines_resize;
mod replies;
mod rows;
mod status;
