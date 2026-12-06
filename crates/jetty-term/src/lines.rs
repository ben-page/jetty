//! Absolute line numbers: [`LineBase`] and the [`LineTracker`] that keeps it.
//!
//! `alacritty_terminal` 0.26 keeps no count of the lines it scrolls into history, but it rotates
//! `Term::selection` with the text on every scroll and drops it whenever the text under it is
//! replaced wholesale. So the tracker parks a sentinel there: an empty selection at `Line(-1)`,
//! the newest history line.
//!
//! **Invariant:** between calls into [`LineTracker`], `Term::selection` holds the sentinel (or
//! `None` once alacritty dropped it). Nothing else in Jetty may use `Term::selection`.
//!
//! After every parse and resize the tracker finds the sentinel's line `L`: `-1 - L` lines
//! scrolled up (negative for a reverse scroll at the top of the primary screen, exactly as
//! alacritty moves its own selection there). It adds that to `scrolled` and puts the sentinel
//! back. A dropped sentinel (screen or scrollback cleared, reset, alternate screen switch, column
//! resize) means lines can no longer be followed: the epoch advances and `scrolled` restarts so
//! the oldest held line is 0.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::Term;

/// Where absolute line numbers stand. Within one epoch, absolute line
/// `scrolled + l` is live-relative line `l` (0 = top of the live screen),
/// and the oldest line still held is `scrolled - history`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineBase {
    /// Advances whenever lines can no longer be followed (clear, reset, alternate screen,
    /// column resize); absolute lines from another epoch name nothing.
    pub epoch: u32,
    /// Lines scrolled into history during this epoch, counted from the oldest line held when it
    /// began.
    pub scrolled: u64,
}

/// Where the sentinel sits between calls: the newest history line.
const SENTINEL: Line = Line(-1);

/// How far below [`SENTINEL`] one call can move it and still be found. One `feed` parses at most
/// a 1 MiB PTY batch plus a 2 MiB synchronized-update buffer, so at most ~3 Mi line feeds; past
/// this the tracker starts a new epoch rather than guess.
const MAX_SCROLL: i32 = 1 << 22;

/// Keeps a terminal's [`LineBase`] by following a sentinel in `Term::selection`.
#[derive(Debug, Default)]
pub(crate) struct LineTracker {
    base: LineBase,
}

impl LineTracker {
    /// The current base.
    pub(crate) fn base(&self) -> LineBase {
        self.base
    }

    /// Parks the sentinel in `term.selection`. Call once at creation; the tracker reinstalls it
    /// after every update.
    #[allow(clippy::unused_self)] // the sentinel is this tracker's; installing goes through it
    pub(crate) fn install<L>(&self, term: &mut Term<L>) {
        term.selection = Some(Selection::new(
            SelectionType::Simple,
            Point::new(SENTINEL, Column(0)),
            Side::Left,
        ));
    }

    /// Accounts for lines the parser scrolled. Call after every `advance` and `stop_sync`.
    pub(crate) fn after_parse<L>(&mut self, term: &mut Term<L>) {
        self.update(term);
    }

    /// Accounts for lines a resize moved into or out of history. Call after every `resize`.
    pub(crate) fn after_resize<L>(&mut self, term: &mut Term<L>) {
        self.update(term);
    }

    fn update<L>(&mut self, term: &mut Term<L>) {
        let line = match &term.selection {
            // Fast path: nothing scrolled.
            Some(s) if s.intersects_range(SENTINEL..=SENTINEL) => return,
            Some(s) => find_line(s, term.screen_lines()),
            None => None,
        };
        if let Some(l) = line {
            let delta = i64::from(SENTINEL.0) - i64::from(l.0);
            self.base.scrolled = self.base.scrolled.saturating_add_signed(delta);
        } else {
            self.base.epoch = self.base.epoch.wrapping_add(1);
            self.base.scrolled = u64::try_from(term.history_size()).unwrap_or(u64::MAX);
        }
        self.install(term);
    }
}

/// The sentinel's line, by binary search over `(SENTINEL - MAX_SCROLL, screen_lines]`, or `None`
/// if it lies outside. The sentinel is empty, so `..=x` intersects it exactly when `x >= L`.
fn find_line(s: &Selection, screen_lines: usize) -> Option<Line> {
    let reaches = |x: i32| s.intersects_range(..=Line(x));
    let mut lo = SENTINEL.0 - MAX_SCROLL;
    let mut hi = i32::try_from(screen_lines).unwrap_or(i32::MAX);
    if reaches(lo) || !reaches(hi) {
        return None;
    }
    // Invariant: !reaches(lo) && reaches(hi).
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if reaches(mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    Some(Line(hi))
}
