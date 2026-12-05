//! Compact row encoding: runs of identically styled text instead of one record per cell.
//!
//! Rules (shared by encoder and decoder):
//! - Callers do **not** push the spacer cell that follows a wide character; the wide base
//!   cell carries [`flags::WIDE`] and each base char of a `WIDE` run spans two cells.
//! - Zero-width characters (combining marks, etc.) are appended to the preceding base char.
//! - Trailing default-styled blanks are trimmed by [`RowBuilder::finish`]; [`decode_row`]
//!   pads back to the requested width.

use serde::{Deserialize, Serialize};
use unicode_width::UnicodeWidthChar;

/// Style flag bits for [`Style::flags`].
pub mod flags {
    /// Bold.
    pub const BOLD: u16 = 1;
    /// Italic.
    pub const ITALIC: u16 = 2;
    /// Underline.
    pub const UNDERLINE: u16 = 4;
    /// Inverse video.
    pub const INVERSE: u16 = 8;
    /// Dim.
    pub const DIM: u16 = 16;
    /// The base char spans two cells.
    pub const WIDE: u16 = 32;
    /// Strikethrough.
    pub const STRIKE: u16 = 64;
    /// Hidden text.
    pub const HIDDEN: u16 = 128;
}

/// A cell colour.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[non_exhaustive]
pub enum Color {
    /// The terminal's default foreground or background.
    #[default]
    Default,
    /// A palette index.
    Indexed(u8),
    /// A true colour.
    Rgb(u8, u8, u8),
}

/// Colours and attribute flags of a cell. See [`flags`].
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[non_exhaustive]
pub struct Style {
    /// Foreground colour.
    pub fg: Color,
    /// Background colour.
    pub bg: Color,
    /// Attribute bits from [`flags`].
    pub flags: u16,
}

/// A maximal sequence of cells sharing one style.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[non_exhaustive]
pub struct Run {
    /// Style of every cell in the run.
    pub style: Style,
    /// The cells' text: one base char per cell (two cells if `WIDE`), each followed by its
    /// zero-width chars.
    pub text: String,
}

/// One screen row, as runs.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[non_exhaustive]
pub struct EncodedRow {
    /// Row index within the viewport.
    pub index: u16,
    /// Runs left to right, trailing default blanks trimmed.
    pub runs: Vec<Run>,
}

/// Builds [`EncodedRow`]s cell by cell, keeping its scratch buffer across rows.
#[derive(Debug, Default)]
pub struct RowBuilder {
    runs: Vec<Run>,
    cur: String,
    cur_style: Style,
    /// Run count of the previous row, used to pre-size the next.
    last_runs: usize,
}

impl RowBuilder {
    /// An empty builder.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one cell: `ch` plus its zero-width characters. Do not push wide spacers.
    pub fn push_cell(&mut self, ch: char, zerowidth: &[char], style: Style) {
        if style != self.cur_style {
            self.flush();
            self.cur_style = style;
        }
        self.cur.push(ch);
        self.cur.extend(zerowidth);
    }

    /// Finishes the current row, trimming trailing default blanks, and resets the builder.
    pub fn finish(&mut self, index: u16) -> EncodedRow {
        self.flush();
        while let Some(last) = self.runs.last_mut() {
            if last.style == Style::default() {
                let trimmed = last.text.trim_end_matches(' ').len();
                last.text.truncate(trimmed);
                if last.text.is_empty() {
                    self.runs.pop();
                    continue;
                }
            }
            break;
        }
        self.last_runs = self.runs.len();
        self.cur_style = Style::default();
        let runs = std::mem::replace(&mut self.runs, Vec::with_capacity(self.last_runs));
        EncodedRow { index, runs }
    }

    /// Moves the pending text into a run. `cur` keeps its capacity.
    fn flush(&mut self) {
        if !self.cur.is_empty() {
            self.runs.push(Run {
                style: self.cur_style,
                text: self.cur.clone(),
            });
            self.cur.clear();
        }
    }
}

/// A decoded screen cell.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct DecodedCell {
    /// The cell's text (base char plus zero-width chars); empty for a spacer.
    pub text: String,
    /// The cell's style.
    pub style: Style,
    /// True for the second cell of a wide character.
    pub wide_spacer: bool,
}

/// Returns the next cell of `out`, reusing an existing one (and its `String` buffer) if any.
fn slot(out: &mut Vec<DecodedCell>, n: usize) -> &mut DecodedCell {
    if n == out.len() {
        out.push(DecodedCell::default());
    }
    let cell = &mut out[n];
    cell.text.clear();
    cell
}

/// Expands `row` into exactly `cols` cells in `out`, padding with default blanks, re-inserting
/// wide spacers, and reusing the `String` buffers already in `out`.
pub fn decode_row(row: &EncodedRow, cols: u16, out: &mut Vec<DecodedCell>) {
    let cols = usize::from(cols);
    let mut n = 0;
    'runs: for run in &row.runs {
        let wide = run.style.flags & flags::WIDE != 0;
        for ch in run.text.chars() {
            if ch.width() == Some(0) && n > 0 {
                // After a wide base the spacer was already emitted; attach to the base.
                let base = if out[n - 1].wide_spacer { n - 2 } else { n - 1 };
                out[base].text.push(ch);
                continue;
            }
            if n >= cols {
                break 'runs;
            }
            let cell = slot(out, n);
            cell.text.push(ch);
            cell.style = run.style;
            cell.wide_spacer = false;
            n += 1;
            if wide && n < cols {
                let spacer = slot(out, n);
                spacer.style = run.style;
                spacer.wide_spacer = true;
                n += 1;
            }
        }
    }
    while n < cols {
        let cell = slot(out, n);
        cell.text.push(' ');
        cell.style = Style::default();
        cell.wide_spacer = false;
        n += 1;
    }
    out.truncate(cols);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bold() -> Style {
        Style {
            flags: flags::BOLD,
            ..Style::default()
        }
    }

    #[test]
    fn row_encoding_merges_identical_styles() {
        let mut b = RowBuilder::new();
        b.push_cell('a', &[], Style::default());
        b.push_cell('b', &[], Style::default());
        b.push_cell('c', &[], bold());
        let row = b.finish(3);
        assert_eq!(row.index, 3);
        assert_eq!(row.runs.len(), 2);
        assert_eq!(row.runs[0].text, "ab");
        assert_eq!(row.runs[1].text, "c");
        assert_eq!(row.runs[1].style, bold());
    }

    #[test]
    fn row_roundtrip_with_wide_and_combining() {
        let wide = Style {
            flags: flags::WIDE,
            ..Style::default()
        };
        let mut b = RowBuilder::new();
        b.push_cell('日', &[], wide);
        b.push_cell('e', &['\u{301}'], Style::default());
        b.push_cell('x', &[], Style::default());
        let row = b.finish(0);

        let mut out = Vec::new();
        decode_row(&row, 4, &mut out);
        let expect = vec![
            DecodedCell {
                text: "日".into(),
                style: wide,
                wide_spacer: false,
            },
            DecodedCell {
                text: String::new(),
                style: wide,
                wide_spacer: true,
            },
            DecodedCell {
                text: "e\u{301}".into(),
                style: Style::default(),
                wide_spacer: false,
            },
            DecodedCell {
                text: "x".into(),
                style: Style::default(),
                wide_spacer: false,
            },
        ];
        assert_eq!(out, expect);
    }

    #[test]
    fn trailing_blanks_trimmed_and_padded_back() {
        let mut b = RowBuilder::new();
        for c in "hi   ".chars() {
            b.push_cell(c, &[], Style::default());
        }
        let row = b.finish(0);
        assert_eq!(row.runs.len(), 1);
        assert_eq!(row.runs[0].text, "hi");

        let mut out = Vec::new();
        decode_row(&row, 5, &mut out);
        assert_eq!(out.len(), 5);
        assert!(
            out[2..]
                .iter()
                .all(|c| c.text == " " && c.style == Style::default())
        );

        // A blank row encodes to no runs; styled blanks are kept.
        for _ in 0..3 {
            b.push_cell(' ', &[], Style::default());
        }
        assert_eq!(b.finish(1).runs.len(), 0);
        b.push_cell(' ', &[], bold());
        assert_eq!(b.finish(2).runs.len(), 1);
    }

    #[test]
    fn builder_resets_between_rows() {
        let mut b = RowBuilder::new();
        b.push_cell('a', &[], bold());
        let _ = b.finish(0);
        b.push_cell('z', &[], Style::default());
        let row = b.finish(1);
        assert_eq!(row.runs.len(), 1);
        assert_eq!(row.runs[0].text, "z");
        assert_eq!(row.runs[0].style, Style::default());
    }

    #[test]
    fn decode_reuses_buffers_and_truncates_to_cols() {
        let mut b = RowBuilder::new();
        for c in "abcdef".chars() {
            b.push_cell(c, &[], Style::default());
        }
        let row = b.finish(0);
        let mut out = vec![DecodedCell::default(); 10];
        decode_row(&row, 4, &mut out);
        assert_eq!(out.len(), 4);
        assert_eq!(out[3].text, "d");
    }
}
