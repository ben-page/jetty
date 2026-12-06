//! Absolute line numbers: [`LineBase`] and the [`LineTracker`] that keeps it.
//!
//! **Safety property:** within one epoch, absolute line `N` always names the same text line.
//! Whenever the tracker cannot guarantee that, it advances the epoch, and absolute lines from the
//! old epoch name nothing.
//!
//! `alacritty_terminal` 0.26 keeps no count of the lines it scrolls into history, but it rotates
//! `Term::selection` with the text on every scroll and drops it whenever the text under it is
//! replaced wholesale. So the tracker parks a sentinel there: an empty selection at `Line(-1)`,
//! the newest history line.
//!
//! **Invariant:** between calls into [`LineTracker`], `Term::selection` holds the sentinel (or
//! `None` once alacritty dropped it). Nothing else in Jetty may use `Term::selection`.
//!
//! After every parse and resize the tracker finds the sentinel's line `L`; `-1 - L` lines
//! scrolled up, and it adds that to `scrolled` and puts the sentinel back. The epoch advances
//! instead when:
//! - the sentinel is gone: screen or scrollback cleared, reset, alternate screen switch, column
//!   resize;
//! - a parse leaves it at `L >= 0`: a reverse scroll at the top (RI at row 0, `CSI T`, `CSI L` at
//!   row 0) shifts only screen rows, yet alacritty rotates the sentinel over history too, so
//!   following it would renumber history;
//! - on the primary screen, with history below its cap after the update, the lines counted differ
//!   from the change in history size (a forward and a reverse scroll in one feed);
//! - a rows-only shrink discards non-blank rows below the cursor (growing back brings blank
//!   rows).
//!
//! A new epoch restarts `scrolled` so that the oldest held line is 0.
//!
//! **Known limitations** (pinned by tests named `known_limitation_*`):
//! - With history at its cap, a feed that scrolls both ways with a forward net looks like a plain
//!   forward scroll: the reverse part renumbers history lines without an epoch change.
//! - A scroll inside a region with top 0 and a bottom margin counts as a scroll of the whole
//!   screen (alacritty pushes the top line into history), but the rows below the margin stay
//!   put, so their absolute lines name other text. A scroll inside a region whose top is below
//!   row 0 is not counted at all: its rows change in place, like a redraw. alacritty 0.26 keeps
//!   the scroll region private, so neither is detected.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{Term, TermMode};

/// Where absolute line numbers stand. Within one epoch, absolute line
/// `scrolled + l` is live-relative line `l` (0 = top of the live screen),
/// and the oldest line still held is `scrolled - history`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineBase {
    /// Advances whenever lines can no longer be followed (clear, reset, alternate screen,
    /// column resize, reverse scroll at the top); absolute lines from another epoch name nothing.
    pub epoch: u32,
    /// Lines scrolled into history during this epoch, counted from the oldest line held when it
    /// began.
    pub scrolled: u64,
}

/// Where the sentinel sits between calls: the newest history line.
const SENTINEL: Line = Line(-1);

/// How far below [`SENTINEL`] the search looks. Not a bound on what one call can scroll
/// (`CSI n S` or `CSI n M` can scroll further in one feed): a sentinel past it is treated as
/// lost and the epoch advances, which is always safe.
const MAX_SCROLL: i32 = 1 << 22;

/// What moved the text since the last update.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cause {
    Parse,
    Resize,
}

/// Keeps a terminal's [`LineBase`] by following a sentinel in `Term::selection`.
#[derive(Debug)]
pub(crate) struct LineTracker {
    base: LineBase,
    /// The primary screen's history cap (the configured scrollback).
    cap: usize,
    /// `history_size()` at the last update.
    history: usize,
    /// The pending resize discards non-blank rows below the cursor.
    drops_text: bool,
}

impl LineTracker {
    /// A tracker for a fresh terminal keeping `scrollback` history lines.
    pub(crate) fn new(scrollback: usize) -> Self {
        Self {
            base: LineBase::default(),
            cap: scrollback,
            history: 0,
            drops_text: false,
        }
    }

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
        self.update(term, Cause::Parse);
    }

    /// Notes whether resizing `term` to `cols` x `rows` discards text. Call right before
    /// `resize`. alacritty keeps the cursor on screen and drops the rows below it that no longer
    /// fit: rows `max(rows, cursor + 1)..` of the old screen.
    pub(crate) fn before_resize<L>(&mut self, term: &Term<L>, cols: usize, rows: usize) {
        let grid = term.grid();
        let old_rows = grid.screen_lines();
        // A column change drops the sentinel anyway.
        if cols != grid.columns() || rows >= old_rows {
            return;
        }
        let first = rows.max(usize::try_from(grid.cursor.point.line.0).unwrap_or(0) + 1);
        self.drops_text = (first..old_rows)
            .filter_map(|r| i32::try_from(r).ok())
            .any(|r| !grid[Line(r)].is_clear());
    }

    /// Accounts for lines a resize moved into or out of history. Call after every `resize`.
    pub(crate) fn after_resize<L>(&mut self, term: &mut Term<L>) {
        self.update(term, Cause::Resize);
    }

    fn update<L>(&mut self, term: &mut Term<L>, cause: Cause) {
        let history = term.history_size();
        let line = match &term.selection {
            // Fast path: nothing scrolled.
            Some(s) if s.intersects_range(SENTINEL..=SENTINEL) => Some(SENTINEL),
            Some(s) => find_line(s, term.screen_lines()),
            None => None,
        };
        let delta = line
            .filter(|l| cause == Cause::Resize || l.0 < 0)
            .map(|l| i64::from(SENTINEL.0) - i64::from(l.0))
            .filter(|&d| self.agrees_with_history(term, history, d))
            .filter(|_| !self.drops_text);
        if let Some(d) = delta {
            self.base.scrolled = self.base.scrolled.saturating_add_signed(d);
        } else {
            self.base.epoch = self.base.epoch.wrapping_add(1);
            self.base.scrolled = u64::try_from(history).unwrap_or(u64::MAX);
        }
        self.history = history;
        self.drops_text = false;
        if delta != Some(0) {
            self.install(term);
        }
    }

    /// Whether `delta` lines counted match the change in history size, where that is known to:
    /// on the primary screen (the alternate one keeps no history) with history below its cap
    /// (at the cap, scrolling drops the oldest lines).
    fn agrees_with_history<L>(&self, term: &Term<L>, history: usize, delta: i64) -> bool {
        if history >= self.cap || term.mode().contains(TermMode::ALT_SCREEN) {
            return true;
        }
        let grew = i64::try_from(history).unwrap_or(i64::MAX)
            - i64::try_from(self.history).unwrap_or(i64::MAX);
        delta == grew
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
