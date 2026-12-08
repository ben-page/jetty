//! Absolute line numbers: [`LineBase`] and the [`LineTracker`] that keeps it.
//!
//! **Safety property:** within one epoch, absolute line `N` always names the same text line.
//! Whenever the tracker cannot guarantee that, it advances the epoch, and absolute lines from the
//! old epoch name nothing.
//!
//! rio-vt counts, per grid, the lines dropped from the scrollback ring (`lines_evicted`: history
//! over its cap, the scrollback cleared by `CSI 3J` or `ESC c`, reflow overflow). A line pushed
//! into history is either still held or dropped, so `lines_evicted + history_size` is the number
//! of lines ever pushed into the active grid's history. After every parse and resize the tracker
//! reads that sum: `scrolled` is the sum less its value when the epoch began, plus the history
//! held then. So:
//! - a forward scroll adds the lines it pushes, whether history grows or drops its oldest;
//!   clearing the screen (`CSI 2J`) is one, as it pushes the screen into history;
//! - a reverse scroll at the top (RI at row 0, `CSI T`, `CSI L` at row 0) shifts screen rows only
//!   and leaves history alone: nothing changes, and the screen rows are rewritten in place, as a
//!   redraw does;
//! - clearing the scrollback (`CSI 3J`) and a full reset (`ESC c`) keep `scrolled`; the dropped
//!   lines name nothing;
//! - a rows-only grow pulls lines back out of history: `scrolled` falls by as many, and live row
//!   `r` stays absolute line `scrolled + r`. When the grow needs more rows than history holds and
//!   more than the cap allows, rio-vt counts the blank rows it adds as evicted; no line left the
//!   ring, so the tracker discounts that rise.
//!
//! The epoch advances only when:
//! - the alternate screen is entered or left (a different grid, with its own count). A feed that
//!   both enters and leaves it changes nothing: the primary grid is untouched meanwhile;
//! - the columns change (reflow renumbers wrapped lines);
//! - a rows-only shrink discards non-blank rows below the cursor (growing back brings blank
//!   rows).
//!
//! A new epoch restarts `scrolled` so that the oldest held line is 0.
//!
//! **Known limitation** (pinned by a test named `known_limitation_*`): a scroll inside a region
//! with top 0 and a bottom margin counts as a scroll of the whole screen (rio-vt pushes the top
//! line into history, as alacritty did), but the rows below the margin stay put, so their
//! absolute lines name other text. A scroll inside a region whose top is below row 0 is not
//! counted at all: its rows change in place, like a redraw.

use jetty_vt::{Point, Position, ScreenKind, Terminal};
use rio_vt::crosswords::grid::Dimensions;
use rio_vt::crosswords::pos::Line;
use rio_vt::crosswords::{Crosswords, Mode};
use rio_vt::event::EventListener;

/// Where absolute line numbers stand. Within one epoch, absolute line
/// `scrolled + l` is live-relative line `l` (0 = top of the live screen),
/// and the oldest line still held is `scrolled - history`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineBase {
    /// Advances whenever lines can no longer be followed (alternate screen, column resize, a
    /// shrink that discards text); absolute lines from another epoch name nothing.
    pub epoch: u32,
    /// Lines scrolled into history during this epoch, counted from the oldest line held when it
    /// began.
    pub scrolled: u64,
}

/// Keeps a terminal's [`LineBase`] from rio-vt's count of lines pushed into history.
#[derive(Debug, Default)]
pub(crate) struct LineTracker {
    base: LineBase,
    /// `lines_evicted()` when the epoch began.
    origin: u64,
    /// The alternate screen was active at the last update.
    alt: bool,
    /// The pending resize renumbers lines: a column change, or a shrink that discards text.
    renumbers: bool,
    /// `lines_evicted()` before a pending rows-only grow.
    evicted_before_grow: Option<u64>,
}

impl LineTracker {
    /// A tracker for a fresh terminal.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The current base.
    pub(crate) fn base(&self) -> LineBase {
        self.base
    }

    /// Accounts for lines the parser scrolled. Call after every parse.
    pub(crate) fn after_parse<U: EventListener>(&mut self, term: &Crosswords<U>) {
        let alt = term.mode().contains(Mode::ALT_SCREEN);
        if alt == self.alt {
            self.recount(term);
        } else {
            self.alt = alt;
            self.new_epoch(term);
        }
    }

    /// Notes whether resizing `term` to `cols` x `rows` renumbers lines. Call right before
    /// `resize`. rio-vt keeps the cursor on screen and drops the rows below it that no longer
    /// fit: rows `max(rows, cursor + 1)..` of the old screen.
    pub(crate) fn before_resize<U: EventListener>(
        &mut self,
        term: &Crosswords<U>,
        cols: usize,
        rows: usize,
    ) {
        let grid = &term.grid;
        let old_rows = grid.screen_lines();
        if cols != grid.columns() {
            self.renumbers = true;
            return;
        }
        if rows > old_rows {
            self.evicted_before_grow = Some(term.lines_evicted());
            return;
        }
        if rows == old_rows {
            return;
        }
        let first = rows.max(usize::try_from(grid.cursor.pos.row.0).unwrap_or(0) + 1);
        self.renumbers = (first..old_rows)
            .filter_map(|r| i32::try_from(r).ok())
            .any(|r| !grid[Line(r)].is_clear());
    }

    /// Accounts for lines a resize moved into or out of history. Call after every `resize`.
    pub(crate) fn after_resize<U: EventListener>(&mut self, term: &Crosswords<U>) {
        let grow = self.evicted_before_grow.take();
        if std::mem::take(&mut self.renumbers) {
            self.new_epoch(term);
            return;
        }
        if let Some(before) = grow {
            // A grow evicts no line: whatever rio-vt counted is blank rows (see the module doc).
            let rise = term.lines_evicted().saturating_sub(before);
            self.origin = self.origin.saturating_add(rise);
        }
        self.recount(term);
    }

    fn recount<U: EventListener>(&mut self, term: &Crosswords<U>) {
        let evicted = term.lines_evicted().saturating_sub(self.origin);
        self.base.scrolled = evicted.saturating_add(history(term));
    }

    fn new_epoch<U: EventListener>(&mut self, term: &Crosswords<U>) {
        self.base.epoch = self.base.epoch.wrapping_add(1);
        self.origin = term.lines_evicted();
        self.base.scrolled = history(term);
    }
}

fn history<U: EventListener>(term: &Crosswords<U>) -> u64 {
    u64::try_from(term.history_size()).unwrap_or(u64::MAX)
}

/// Keeps a terminal's [`LineBase`] by following one held row through `jetty-vt`'s positions.
///
/// The anchor is the newest history row, or the top live row while history is empty. After every
/// feed or resize its new place says how far the text scrolled. Where the anchor is gone (the
/// scrollback cleared by `CSI 3 J` or `ESC c`, a single feed that pushes more than the cap, a
/// scroll-off on a screen without history) the epoch advances, which is always safe. A screen
/// switch or a column change advances it too: reflow renumbers wrapped lines.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "wired into TermState in Task 4")
)]
#[derive(Debug)]
pub(crate) struct LineNumbers {
    base: LineBase,
    screen: ScreenKind,
    cols: u16,
    anchor: Option<Anchor>,
}

/// A held row and its absolute line.
#[derive(Debug)]
struct Anchor {
    position: Position,
    line: u64,
}

/// What [`LineNumbers::before_resize`] saw, for [`LineNumbers::after_resize`].
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "wired into TermState in Task 4")
)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct ResizeNote {
    rows: u16,
    last_text_row: Option<u16>,
    scrolled: u64,
    epoch: u32,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "wired into TermState in Task 4")
)]
impl LineNumbers {
    /// Numbering for a fresh terminal: epoch 0, nothing scrolled.
    #[must_use]
    pub(crate) fn new(term: &Terminal) -> Self {
        let base = LineBase::default();
        Self {
            base,
            screen: term.screen_kind(),
            cols: term.size().cols(),
            anchor: Self::anchor(term, base.scrolled),
        }
    }

    /// The current base.
    pub(crate) fn base(&self) -> LineBase {
        self.base
    }

    /// Accounts for lines the engine scrolled. Call after every feed.
    pub(crate) fn refresh(&mut self, term: &Terminal) {
        if term.screen_kind() != self.screen || term.size().cols() != self.cols {
            self.restart(term);
            return;
        }
        let moved = self.anchor.as_ref().and_then(|anchor| {
            let point = term.locate(anchor.position)?;
            let scrolled = i128::from(anchor.line) - i128::from(point.row);
            u64::try_from(scrolled).ok()
        });
        match moved {
            Some(scrolled) => {
                self.base.scrolled = scrolled;
                self.anchor = Self::anchor(term, scrolled);
            }
            None => self.restart(term),
        }
    }

    /// Notes what a resize could discard. Call right before `Terminal::resize`.
    #[must_use]
    pub(crate) fn before_resize(&self, term: &Terminal) -> ResizeNote {
        let last_text_row = term
            .grid()
            .rows()
            .iter()
            .rposition(|row| row.cells().iter().any(|cell| cell.ch() != ' '))
            .and_then(|row| u16::try_from(row).ok());
        ResizeNote {
            rows: term.size().rows(),
            last_text_row,
            scrolled: self.base.scrolled,
            epoch: self.base.epoch,
        }
    }

    /// Accounts for lines a resize moved. Call right after `Terminal::resize`.
    ///
    /// A rows-only shrink pushes the top rows into history and cuts blank rows from the bottom.
    /// When text sat in the rows cut instead, the numbering restarts.
    pub(crate) fn after_resize(&mut self, term: &Terminal, note: ResizeNote) {
        self.refresh(term);
        let rows = term.size().rows();
        if self.base.epoch != note.epoch || rows >= note.rows {
            return;
        }
        let pushed = self.base.scrolled.saturating_sub(note.scrolled);
        let cut = note
            .last_text_row
            .is_some_and(|row| u64::from(row) >= pushed + u64::from(rows));
        if cut {
            self.restart(term);
        }
    }

    fn restart(&mut self, term: &Terminal) {
        let scrolled = u64::try_from(term.grid().history().len()).unwrap_or(u64::MAX);
        self.base = LineBase {
            epoch: self.base.epoch.wrapping_add(1),
            scrolled,
        };
        self.screen = term.screen_kind();
        self.cols = term.size().cols();
        self.anchor = Self::anchor(term, scrolled);
    }

    fn anchor(term: &Terminal, scrolled: u64) -> Option<Anchor> {
        let (row, line) = if term.grid().history().is_empty() {
            (0, scrolled)
        } else {
            (-1, scrolled.saturating_sub(1))
        };
        let position = term.position_at(Point { row, col: 0 })?;
        Some(Anchor { position, line })
    }
}

#[cfg(test)]
mod tests;
