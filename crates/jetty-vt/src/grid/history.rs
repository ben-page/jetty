//! `History`: the rows that scrolled off the top of a screen, oldest first, and the numbering of their lines.

mod lines;

use std::collections::VecDeque;

use super::position::LineOffset;
use super::{Cell, Grid, Row};
use lines::LineIndex;

/// Where a text offset is, relative to the held rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::grid) enum HistoryHit {
    /// The row at this index (0 is the oldest) holds the offset.
    Row(usize),
    /// The text was evicted or cleared.
    Gone,
    /// The text is at or after live row 0.
    Later,
}

/// Scrollback: a bounded queue of rows, the oldest evicted first.
///
/// History also numbers the logical lines of its grid: every held row has a start (a line number and the offset in
/// that line), and the start of live row 0 is kept so numbers continue upward after rows are evicted or cleared. The
/// numbers of held rows never change; a live row's number is derived from the start of live row 0 and the wrap flags
/// above it, so it can change when a flag does (#314 tracks a line id on live rows).
#[derive(Debug)]
pub struct History {
    rows: VecDeque<Row>,
    cap: usize,
    lines: LineIndex,
}

impl History {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            rows: VecDeque::new(),
            cap,
            lines: LineIndex::default(),
        }
    }

    /// The number of rows held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether no row is held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The most rows kept.
    #[must_use]
    pub fn cap(&self) -> usize {
        self.cap
    }

    /// The row `i` places after the oldest.
    #[must_use]
    pub fn get(&self, i: usize) -> Option<&Row> {
        self.rows.get(i)
    }

    /// The rows from the oldest to the newest.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Row> {
        self.rows.iter()
    }

    /// Adds `row` as the newest, numbered as live row 0 was. Returns a row whose buffer the caller can reuse: the
    /// evicted oldest row, or `row` itself when the history keeps nothing.
    pub(crate) fn push(&mut self, row: Row) -> Option<Row> {
        let live = self.lines.live().after(&row);
        if self.cap == 0 {
            self.lines.skip(live);
            return Some(row);
        }
        let evicted = self.evict_if_full();
        self.make_room();
        self.lines.push(self.rows.len(), live);
        self.rows.push_back(row);
        evicted
    }

    fn evict_if_full(&mut self) -> Option<Row> {
        if self.rows.len() < self.cap {
            return None;
        }
        let held = self.rows.len();
        let oldest = self.rows.pop_front()?;
        self.lines.evict_oldest(held, oldest.content_len());
        Some(oldest)
    }

    /// Grows the ring by doubling, never past the cap.
    fn make_room(&mut self) {
        let len = self.rows.len();
        if len == self.rows.capacity() && len < self.cap {
            self.rows.reserve_exact(len.max(16).min(self.cap - len));
        }
    }

    /// Removes and returns the newest row; live row 0 starts where it did.
    pub(crate) fn pop_newest(&mut self) -> Option<Row> {
        let index = self.rows.len().checked_sub(1)?;
        let start = self.row_start(index)?;
        let row = self.rows.pop_back()?;
        self.lines.pop_newest(index + 1, start);
        Some(row)
    }

    /// Makes live row 0 start a new line, for a row move that replaced it: the newest held row, if it wraps, ends
    /// its line ([`Row::end_line`]), and the live start moves to the next line number. Held rows keep their starts,
    /// and no number is reused.
    pub(in crate::grid) fn end_line_before_live(&mut self) {
        if let Some(newest) = self.rows.back_mut().filter(|row| row.wraps()) {
            newest.end_line();
        }
        let live = self.lines.live();
        if live.offset > 0 {
            self.lines.skip(LineOffset {
                line: live.line.saturating_add(1),
                offset: 0,
            });
        }
    }

    /// Drops every row and the ring's capacity. Line numbers are not reused.
    pub(crate) fn clear(&mut self) {
        let Self {
            rows,
            cap: _,
            lines,
        } = self;
        lines.clear(rows.len());
        *rows = VecDeque::new();
    }

    /// Moves live row 0's start to `at`, which must not precede any number already used. The history must hold no
    /// rows: held lines are numbered consecutively up to the live start ([`LineIndex`]), and a jump would break that.
    pub(in crate::grid) fn start_live_at(&mut self, at: LineOffset) {
        debug_assert!(
            self.rows.is_empty(),
            "moving the live start needs an empty history: held lines are numbered consecutively"
        );
        self.lines.skip(at);
    }

    /// Where live row 0 starts.
    pub(in crate::grid) fn live_start(&self) -> LineOffset {
        self.lines.live()
    }

    /// Where the row `index` places after the oldest starts.
    pub(in crate::grid) fn row_start(&self, index: usize) -> Option<LineOffset> {
        let span = self
            .lines
            .span_of_row(index, self.rows.len())
            .filter(|_| index < self.rows.len())?;
        let before = self.rows.range(span.first..index).map(Row::content_len);
        let offset = before.fold(span.base, u32::saturating_add);
        Some(LineOffset {
            line: span.line,
            offset,
        })
    }

    /// The held row holding `at`: the last row of its line that starts at or before it.
    pub(in crate::grid) fn find(&self, at: LineOffset) -> HistoryHit {
        if at >= self.lines.live() {
            return HistoryHit::Later;
        }
        let Some(span) = self.lines.span_of_line(at.line, self.rows.len()) else {
            return HistoryHit::Gone;
        };
        if at.offset < span.base {
            return HistoryHit::Gone;
        }
        let mut hit = span.first;
        let mut start = span.base;
        for (index, row) in self.rows.range(span.first..span.end).enumerate() {
            if start > at.offset {
                break;
            }
            hit = span.first + index;
            start = start.saturating_add(row.content_len());
        }
        HistoryHit::Row(hit)
    }

    /// Removes every held row and returns them oldest first, with where the first starts (or where the live screen
    /// starts when none was held). Line numbers are kept, as in [`clear`](Self::clear). Used by a reflow, which
    /// puts the rewrapped rows back with [`rebuild`](Self::rebuild).
    pub(in crate::grid) fn take_rows(&mut self) -> (LineOffset, Vec<Row>) {
        let first = self.row_start(0).unwrap_or_else(|| self.lines.live());
        self.lines.clear(self.rows.len());
        (first, self.rows.drain(..).collect())
    }

    /// Replaces the held rows with `rows`, which start at `starts`, keeping the newest `cap`; live row 0 starts at
    /// `live`. Used after a reflow.
    pub(in crate::grid) fn rebuild(
        &mut self,
        rows: Vec<Row>,
        starts: &[LineOffset],
        live: LineOffset,
    ) {
        debug_assert_eq!(rows.len(), starts.len(), "every row needs a start");
        let dropped = rows.len().saturating_sub(self.cap);
        self.rows.clear();
        self.rows.reserve_exact(rows.len() - dropped);
        self.rows.extend(rows.into_iter().skip(dropped));
        self.lines
            .rebuild(starts.get(dropped..).unwrap_or_default(), live);
    }
}

impl Grid {
    /// Pushes the screen's text into history, then blanks every row with `blank`. Blank rows after the last
    /// non-blank one are not pushed.
    pub(crate) fn push_screen(&mut self, blank: Cell) {
        let pushed = self
            .rows
            .iter()
            .rposition(|row| !row.is_blank())
            .map_or(0, |last| last + 1);
        if let (Some(last), Ok(n)) = (self.size.rows().checked_sub(1), u16::try_from(pushed)) {
            self.scroll_up(0..=last, n, blank);
        }
        let cols = usize::from(self.size.cols());
        for row in &mut self.rows {
            row.reset(cols, blank);
        }
        self.damage.mark_range(0..self.size.rows());
    }

    /// Drops the scrollback; line numbers are not reused.
    pub(crate) fn clear_history(&mut self) {
        self.history.clear();
    }

    /// Blanks every row and drops the scrollback (RIS), keeping the size, the history's cap and the row buffers.
    /// The live rows are numbered after every line the grid held, so a position taken before names nothing after.
    /// Every row is damaged.
    pub(crate) fn reset(&mut self) {
        let next = self
            .live_starts()
            .last()
            .map_or(self.history.live_start().line, |start| start.line)
            .saturating_add(1);
        let Self {
            rows,
            size,
            history,
            damage,
        } = self;
        history.clear();
        history.start_live_at(LineOffset {
            line: next,
            offset: 0,
        });
        let cols = usize::from(size.cols());
        for row in rows {
            row.reset(cols, Cell::BLANK);
        }
        damage.mark_all();
    }
}

#[cfg(test)]
impl History {
    /// Moves the live start, to test offsets near `u32::MAX`.
    pub(in crate::grid) fn set_live_for_test(&mut self, at: LineOffset) {
        self.lines.skip(at);
    }
}

#[cfg(test)]
mod tests;
