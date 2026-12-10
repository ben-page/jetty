//! The text of a logical line, with a map from bytes back to cells.

use super::lines::{Lines, head};
use super::{QueryError, active_point, to_position};
use crate::grid::{Point, Position, Row};
use crate::state::Screens;

/// The text of a window of a logical line and where each of its characters sits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineText {
    /// The text: every cell's character and its zero-width marks, in order, soft-wrapped rows joined with nothing
    /// between them. Empty cells inside the line are spaces; trailing empty cells of the line's last row are left
    /// out.
    pub text: String,
    /// The byte offset in `text` at which each cell's text starts, with the cell's position, ascending. A wide
    /// character has one entry, at its first cell; its spacer has none.
    pub starts: Vec<(usize, Position)>,
    /// Whether the logical line goes on before the window's first character, including when its earlier rows were
    /// evicted from the history or cleared.
    pub cut_start: bool,
    /// Whether the logical line goes on after the window's last character.
    pub cut_end: bool,
}

/// Fills `out` with the window of `at`'s logical line that is at most `max_rows` rows and `max_bytes` bytes and
/// centred on `at`, and returns the byte offset of `at` in `out.text` (a spacer answers for its wide character).
///
/// `out` is cleared and refilled, so a buffer that has grown is reused. When `at` is past the line's last text (in
/// the trimmed blanks) the offset is the end of the text. The window is cut at cell boundaries, and
/// [`LineText::cut_start`] and [`LineText::cut_end`] say whether the line goes on past either end.
pub(crate) fn line_text(
    screens: &Screens,
    at: Position,
    max_rows: usize,
    max_bytes: usize,
    out: &mut LineText,
) -> Result<usize, QueryError> {
    let at = active_point(screens, at)?;
    let lines = Lines::new(&screens.active().grid);
    out.text.clear();
    out.starts.clear();
    out.cut_start = false;
    out.cut_end = false;
    let Some(row) = lines.row(at.row) else {
        return Ok(0);
    };
    let at = Point {
        col: u16::try_from(head(row, usize::from(at.col))).unwrap_or(at.col),
        ..at
    };
    let logical = lines.logical_within(at.row, max_rows);
    let (first, last) = row_window(*logical.start(), *logical.end(), at.row, max_rows);
    let wraps = |row: i64| lines.row(row).is_some_and(Row::wraps);
    // The row above wraps into the window, or the window's first row continues a row that was evicted or cleared
    // (its text starts past offset 0 of its line).
    out.cut_start = wraps(first - 1)
        || screens
            .active()
            .grid
            .position_at(Point { row: first, col: 0 })
            .is_some_and(|start| start.offset > 0);
    out.cut_end = wraps(last) && lines.row(last + 1).is_some();
    let mut offset = None;
    let cols = lines.cols().saturating_sub(1);
    for cell in lines.text_cells(
        Point { row: first, col: 0 },
        Point {
            row: last,
            col: cols,
        },
    ) {
        if offset.is_none() && (cell.point.row, cell.point.col) >= (at.row, at.col) {
            offset = Some(out.text.len());
        }
        out.starts
            .push((out.text.len(), to_position(screens, cell.point)?));
        out.text.push(cell.ch);
        out.text.push_str(cell.marks);
    }
    let offset = offset.unwrap_or(out.text.len());
    Ok(cut(out, offset, max_bytes))
}

/// The rows `first..=last` of `lo..=hi`, at most `max_rows` (at least 1), centred on `row`; a window that runs past
/// an end of the line takes the rows it lost from the other side.
fn row_window(lo: i64, hi: i64, row: i64, max_rows: usize) -> (i64, i64) {
    let max = i64::try_from(max_rows.max(1)).unwrap_or(i64::MAX);
    let before = (max - 1) / 2;
    let (mut first, mut last) = (
        row.saturating_sub(before),
        row.saturating_add(max - 1 - before),
    );
    if first < lo {
        last = last.saturating_add(lo - first);
        first = lo;
    }
    if last > hi {
        first = first.saturating_sub(last - hi);
        last = hi;
    }
    (first.max(lo), last)
}

/// Cuts `out` to at most `max_bytes` bytes of whole cells, centred on `offset`, and marks the ends it cut; returns the
/// offset's new value.
fn cut(out: &mut LineText, offset: usize, max_bytes: usize) -> usize {
    let len = out.text.len();
    if len <= max_bytes {
        return offset;
    }
    let want = offset.saturating_sub(max_bytes / 2).min(len - max_bytes);
    let end_of = |starts: &[(usize, Position)], index: usize| {
        starts.get(index + 1).map_or(len, |&(start, _)| start)
    };
    let from = out.starts.partition_point(|&(start, _)| start < want);
    let mut to = from;
    while to < out.starts.len() && end_of(&out.starts, to) <= want + max_bytes {
        to += 1;
    }
    let low = out.starts.get(from).map_or(len, |&(start, _)| start);
    let high = if to > from {
        end_of(&out.starts, to - 1)
    } else {
        low
    };
    out.cut_start |= low > 0;
    out.cut_end |= high < len;
    out.text.truncate(high);
    out.text.drain(..low);
    out.starts.truncate(to);
    out.starts.drain(..from);
    for (start, _) in &mut out.starts {
        *start -= low;
    }
    offset.clamp(low, high) - low
}
