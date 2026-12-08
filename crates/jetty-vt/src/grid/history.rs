//! `History`: the rows that scrolled off the top of a screen, oldest first, and the numbering of their lines.

mod lines;

use std::collections::VecDeque;

use super::position::{LineOffset, content_len};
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
/// that line), and the start of live row 0 is kept so numbers continue upward after rows are evicted or cleared.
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
        self.lines.evict_oldest(held, content_len(&oldest));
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

    /// Applies `edit` to every held row, then renumbers the rows from the first one's start: an edit that changes
    /// how many cells a wrapping row holds moves the starts of the rows after it.
    pub(in crate::grid) fn edit_rows(&mut self, edit: impl FnMut(&mut Row)) {
        let Some(first) = self.row_start(0) else {
            return;
        };
        self.rows.iter_mut().for_each(edit);
        let mut next = first;
        let starts: Vec<LineOffset> = self
            .rows
            .iter()
            .map(|row| {
                let start = next;
                next = start.after(row);
                start
            })
            .collect();
        self.lines.rebuild(&starts, next);
    }

    /// Drops every row. Line numbers are not reused.
    pub(crate) fn clear(&mut self) {
        self.lines.clear(self.rows.len());
        self.rows.clear();
    }

    /// Moves live row 0's start to `at`, which must not precede any number already used.
    pub(in crate::grid) fn start_live_at(&mut self, at: LineOffset) {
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
        let before = self.rows.range(span.first..index).map(content_len);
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
            start = start.saturating_add(content_len(row));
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
            .rposition(|row| !is_blank(row))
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

    /// Numbers this grid's live rows after every line `earlier` ever held, so that no position taken on `earlier`
    /// names text here.
    pub(crate) fn number_after(&mut self, earlier: &Grid) {
        let next = earlier
            .live_starts()
            .last()
            .map_or(earlier.history.live_start().line, |start| start.line)
            .saturating_add(1);
        self.history.start_live_at(LineOffset {
            line: next,
            offset: 0,
        });
    }
}

/// Whether the row is untouched: every cell blank, no marks, no exit status and not wrapping.
pub(in crate::grid) fn is_blank(row: &Row) -> bool {
    !row.wraps()
        && row.marks().is_empty()
        && row.exit_status().is_none()
        && row.cells().iter().all(|cell| *cell == Cell::BLANK)
}

#[cfg(test)]
impl History {
    /// Moves the live start, to test offsets near `u32::MAX`.
    pub(in crate::grid) fn set_live_for_test(&mut self, at: LineOffset) {
        self.lines.skip(at);
    }
}

#[cfg(test)]
mod tests {
    use super::super::MarkKinds;
    use super::super::position::testing::{grid, history_text, row, screen_text};
    use super::super::{Color, Style, Styles};
    use super::*;

    fn at(line: u64, offset: u32) -> LineOffset {
        LineOffset { line, offset }
    }

    fn texts(history: &History) -> Vec<String> {
        history.iter().map(Row::text).collect()
    }

    fn history(cap: usize, rows: &[&str]) -> History {
        let mut history = History::new(cap);
        for text in rows {
            history.push(row(5, text));
        }
        history
    }

    #[test]
    fn push_below_the_cap_keeps_every_row() {
        let mut history = History::new(3);
        assert!(history.push(row(5, "a")).is_none());
        assert!(history.push(row(5, "b")).is_none());
        assert_eq!(history.len(), 2);
        assert_eq!(history.get(0).map(Row::text).as_deref(), Some("a"));
        assert_eq!(texts(&history), ["a", "b"]);
    }

    #[test]
    fn push_at_the_cap_returns_the_oldest_for_reuse() {
        let mut history = History::new(2);
        history.push(row(5, "a"));
        history.push(row(5, "b"));
        let evicted = history.push(row(5, "c"));
        assert_eq!(evicted.as_ref().map(Row::text).as_deref(), Some("a"));
        assert_eq!(texts(&history), ["b", "c"]);
    }

    #[test]
    fn cap_zero_returns_the_pushed_row() {
        let mut history = History::new(0);
        let returned = history.push(row(5, "a"));
        assert_eq!(returned.as_ref().map(Row::text).as_deref(), Some("a"));
        assert_eq!(history.len(), 0);
        assert_eq!(history.live_start(), at(1, 0));
    }

    #[test]
    fn capacity_never_exceeds_the_cap() {
        let mut capped = History::new(100);
        for _ in 0..1_000 {
            capped.push(row(5, "x"));
        }
        assert!(capped.rows.capacity() <= 100);
        let mut roomy = History::new(10_000);
        for _ in 0..20 {
            roomy.push(row(5, "x"));
        }
        assert!(
            (20..=32).contains(&roomy.rows.capacity()),
            "{}",
            roomy.rows.capacity()
        );
    }

    #[test]
    fn pushed_rows_are_numbered_from_the_live_line() {
        let history = history(9, &["a", "bcdef+", "gh"]);
        assert_eq!(history.row_start(0), Some(at(0, 0)));
        assert_eq!(history.row_start(1), Some(at(1, 0)));
        assert_eq!(history.row_start(2), Some(at(1, 5)));
        assert_eq!(history.live_start(), at(2, 0));
        assert_eq!(history.row_start(3), None);
    }

    #[test]
    fn a_leading_spacer_is_not_counted() {
        let history = history(9, &["abcd>+", "中"]);
        assert_eq!(history.row_start(1), Some(at(0, 4)));
        assert_eq!(content_len(history.get(0).expect("row 0")), 4);
    }

    #[test]
    fn evicting_a_line_head_keeps_its_offsets() {
        let history = history(2, &["abcde+", "fghij+", "k"]);
        assert_eq!(texts(&history), ["fghij", "k"]);
        assert_eq!(history.row_start(0), Some(at(0, 5)));
        assert_eq!(history.row_start(1), Some(at(0, 10)));
    }

    #[test]
    fn evicting_whole_lines_moves_the_oldest_line() {
        let history = history(1, &["a", "b", "c"]);
        assert_eq!(history.row_start(0), Some(at(2, 0)));
    }

    #[test]
    fn pop_newest_returns_rows_to_the_live_screen() {
        let mut history = history(9, &["a", "bcdef+", "gh"]);
        let mut popped = Vec::new();
        while let Some(row) = history.pop_newest() {
            popped.push((row.text(), history.live_start()));
        }
        let expected = [("gh", at(1, 5)), ("bcdef", at(1, 0)), ("a", at(0, 0))];
        assert_eq!(popped.len(), expected.len());
        for ((text, live), (want_text, want_live)) in popped.iter().zip(expected) {
            assert_eq!((text.as_str(), *live), (want_text, want_live));
        }
        assert!(history.pop_newest().is_none());
    }

    #[test]
    fn clear_forgets_rows_but_not_numbers() {
        let mut history = history(9, &["a", "b", "c"]);
        history.clear();
        assert_eq!(history.len(), 0);
        assert_eq!(history.live_start(), at(3, 0));
        history.push(row(5, "d"));
        assert_eq!(history.row_start(0), Some(at(3, 0)));
    }

    #[test]
    fn find_names_the_row_holding_an_offset() {
        let mut history = history(3, &["abcde+", "fgh", "x"]);
        assert_eq!(history.find(at(0, 7)), HistoryHit::Row(1));
        assert_eq!(history.find(at(0, 99)), HistoryHit::Row(1));
        assert_eq!(history.find(at(1, 0)), HistoryHit::Row(2));
        assert_eq!(history.find(at(2, 0)), HistoryHit::Later);
        history.push(row(5, "y"));
        assert_eq!(history.find(at(0, 2)), HistoryHit::Gone);
        assert_eq!(history.find(at(0, 7)), HistoryHit::Row(0));
    }

    #[test]
    fn rebuild_keeps_the_newest_cap_rows() {
        let mut history = History::new(2);
        let rows = vec![row(2, "ab+"), row(2, "cd+"), row(2, "e")];
        history.rebuild(rows, &[at(4, 0), at(4, 2), at(4, 4)], at(5, 0));
        assert_eq!(texts(&history), ["cd", "e"]);
        assert_eq!(history.row_start(0), Some(at(4, 2)));
        assert_eq!(history.row_start(1), Some(at(4, 4)));
        assert_eq!(history.live_start(), at(5, 0));
    }

    #[test]
    fn push_screen_pushes_rows_up_to_the_last_non_blank() {
        let mut grid = grid(5, 4, 10, &["a", "", "b", ""]);
        grid.push_screen(Cell::BLANK);
        assert_eq!(history_text(&grid), ["a", "", "b"]);
        assert_eq!(screen_text(&grid), ["", "", "", ""]);
        assert_eq!(grid.history().live_start(), at(3, 0));
    }

    #[test]
    fn push_screen_keeps_a_marked_row_below_the_text() {
        let mut grid = grid(5, 3, 10, &["a"]);
        grid.rows[2].set_marks(MarkKinds::PROMPT);
        grid.push_screen(Cell::BLANK);
        assert_eq!(history_text(&grid), ["a", "", ""]);
        assert_eq!(
            grid.history().get(2).map(Row::marks),
            Some(MarkKinds::PROMPT)
        );
    }

    #[test]
    fn push_screen_of_a_blank_screen_pushes_nothing() {
        let mut grid = grid(5, 2, 10, &[]);
        grid.push_screen(Cell::BLANK);
        assert!(grid.history().is_empty());
        assert_eq!(grid.history().live_start(), at(0, 0));
    }

    #[test]
    fn push_screen_keeps_a_wrapped_line_whole() {
        let mut grid = grid(5, 3, 10, &["abcde+", "fg", ""]);
        grid.push_screen(Cell::BLANK);
        assert_eq!(history_text(&grid), ["abcde", "fg"]);
        assert!(grid.history().get(0).is_some_and(Row::wraps));
        assert_eq!(grid.history().row_start(1), Some(at(0, 5)));
    }

    #[test]
    fn push_screen_fills_with_the_blank_cell() {
        let mut styles = Styles::new();
        let blue = styles.intern(&Style {
            bg: Color::Indexed(4),
            ..Style::default()
        });
        let blank = Cell::new(' ', blue);
        let mut grid = grid(5, 3, 10, &["a", "b"]);
        grid.push_screen(blank);
        assert!(
            grid.rows()
                .iter()
                .all(|row| row.cells().iter().all(|cell| *cell == blank))
        );
    }

    fn blank_row() -> Row {
        Row::new(5, Cell::BLANK)
    }

    #[test]
    fn is_blank_accepts_a_default_row() {
        assert!(is_blank(&blank_row()));
    }

    #[test]
    fn is_blank_rejects_text() {
        assert!(!is_blank(&row(5, "a")));
    }

    #[test]
    fn is_blank_rejects_a_styled_cell() {
        let mut styles = Styles::new();
        let blue = styles.intern(&Style {
            bg: Color::Indexed(4),
            ..Style::default()
        });
        let mut tinted = blank_row();
        tinted.put(2, Cell::new(' ', blue));
        assert!(!is_blank(&tinted));
    }

    #[test]
    fn is_blank_rejects_a_zero_width_mark() {
        let mut marked = blank_row();
        assert!(marked.push_zero_width(1, '\u{301}'));
        assert!(!is_blank(&marked));
    }

    #[test]
    fn is_blank_rejects_shell_marks() {
        let mut marked = blank_row();
        marked.set_marks(MarkKinds::PROMPT);
        assert!(!is_blank(&marked));
    }

    #[test]
    fn is_blank_rejects_an_exit_status() {
        let mut status = blank_row();
        status.set_exit_status(Some(0));
        assert!(!is_blank(&status));
    }

    #[test]
    fn is_blank_rejects_a_wrapping_row() {
        let mut wrapping = blank_row();
        wrapping.set_wraps(true);
        assert!(!is_blank(&wrapping));
    }
}
