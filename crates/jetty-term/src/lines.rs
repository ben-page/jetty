//! Absolute line numbers: [`LineBase`] and the [`LineNumbers`] that keep it.
//!
//! **Safety property:** within one epoch, absolute line `N` always names the same text line.
//! Whenever the numbering cannot guarantee that, it advances the epoch, and absolute lines from the
//! old epoch name nothing.
//!
//! The engine does not count the rows it scrolled into history. [`LineNumbers`] holds one row
//! through the engine's positions (the newest history row, or the top live row while history is
//! empty) and reads where it is after every feed and resize; `scrolled` follows. Where that row is
//! gone (the scrollback cleared by `CSI 3 J` or `ESC c`, a single feed that pushes more than the
//! scrollback cap, a scroll-off on a screen without history) the epoch advances, which is always
//! safe. It advances too when the screen changes (the alternate screen), the columns change
//! (reflow renumbers wrapped lines) or a rows-only shrink cuts text from the bottom.
//!
//! This stands until the wire carries the engine's positions.

use jetty_vt::{Point, Position, ScreenKind, Terminal};

/// Where absolute line numbers stand. Within one epoch, absolute line
/// `scrolled + l` is live-relative line `l` (0 = top of the live screen),
/// and the oldest line still held is `scrolled - history`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineBase {
    /// Advances whenever lines can no longer be followed: a screen switch, a column resize, a
    /// shrink that discards text, `CSI 3 J`, `ESC c`, a single feed that pushes more lines than
    /// the scrollback holds, or a scroll-off on a screen without history (alternate screen,
    /// scrollback 0). Absolute lines from another epoch name nothing.
    pub epoch: u32,
    /// Lines scrolled into history during this epoch, counted from the oldest line held when it
    /// began.
    pub scrolled: u64,
}

/// Keeps a terminal's [`LineBase`] by following one held row through `jetty-vt`'s positions.
///
/// The anchor is the newest history row, or the top live row while history is empty. After every
/// feed or resize its new place says how far the text scrolled. Where the anchor is gone (the
/// scrollback cleared by `CSI 3 J` or `ESC c`, a single feed that pushes more than the cap, a
/// scroll-off on a screen without history) the epoch advances, which is always safe. A screen
/// switch or a column change advances it too: reflow renumbers wrapped lines.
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
#[derive(Clone, Copy, Debug)]
pub(crate) struct ResizeNote {
    rows: u16,
    last_text_row: Option<u16>,
    scrolled: u64,
    epoch: u32,
}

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
    #[must_use]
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
