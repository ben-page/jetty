//! [`TermState`]: one emulated terminal.

use std::time::Instant;

use jetty_core::{ShellMark, StatusReport, TerminalNotification};
use jetty_protocol::{CursorView, Modes, Pos};
use jetty_vt::{CellKind, Size};

use crate::batch::EventBatch;
use crate::encode::RawRows;
use crate::events::Events;
use crate::modes::{modes_of, shape_of};
use crate::notify::Osc99;
use crate::policy::engine_config;
use crate::wire::from_wire;

/// Something the terminal wants the server to act on, produced by [`TermState::feed`] into an
/// [`EventBatch`]. Query replies are not events: they are the batch's reply bytes.
///
/// Engine events not listed here are deliberately ignored: progress (OSC 9;4) and the icon name
/// have no consumer yet.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TermEvent {
    /// The program set the window title (already sanitised).
    Title(String),
    /// The program reset the window title.
    ResetTitle,
    /// OSC 7 working-directory report: the URL's host (empty for none) and its decoded path.
    /// Whether the host is this machine is the consumer's call ([`is_local_host`](crate::is_local_host)).
    Cwd {
        /// The URL's host, as sent.
        host: String,
        /// The absolute path, percent-decoded.
        path: String,
    },
    /// Bell.
    Bell,
    /// OSC 133/633 shell mark (prompt, command start/end, command line).
    Shell(ShellMark),
    /// OSC 7501 program status report (validated).
    ProgramStatus(StatusReport),
    /// A complete OSC 9, 99 or 777 notification; one event per notification.
    Notification(TerminalNotification),
}

/// How much of the viewport changed since the last [`TermState::take_damage`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DamageKind {
    /// Nothing changed.
    None,
    /// Only the returned rows changed.
    Partial,
    /// Everything changed; all rows are returned.
    Full,
}

/// One emulated terminal: screen, scrollback, modes and the policies for the engine's events.
pub struct TermState {
    pub(crate) term: jetty_vt::Terminal,
    /// OSC 99 notification chunks still being assembled.
    osc99: Osc99,
}

impl TermState {
    /// A blank terminal of `cols` x `rows` (each at least 1) keeping `scrollback` history lines.
    ///
    /// The kitty keyboard protocol is off, as in [`with_kitty_keyboard`](Self::with_kitty_keyboard)
    /// with `false`; production terminals come from that constructor, so this is for tests and benches.
    #[must_use]
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        Self::with_kitty_keyboard(cols, rows, scrollback, false)
    }

    /// Like [`new`](Self::new), with the kitty keyboard protocol on or off. Off, the engine neither
    /// tracks the flags a program sets (`CSI > flags u`) nor answers `CSI ? u`, so programs detect
    /// no support and keys stay legacy.
    #[must_use]
    pub fn with_kitty_keyboard(
        cols: u16,
        rows: u16,
        scrollback: usize,
        kitty_keyboard: bool,
    ) -> Self {
        let term = jetty_vt::Terminal::new(engine_config(cols, rows, scrollback, kitty_keyboard));
        Self {
            term,
            osc99: Osc99::default(),
        }
    }

    /// Parses `bytes` from the PTY, read at `now`, and writes the resulting [`TermEvent`]s and
    /// query replies into `out`, within its bounds: the events in the byte order of what caused
    /// them, the replies in the order of their queries. Several reads of one batch go into the
    /// same `out`, so the bounds hold across them. A synchronized update whose deadline is at
    /// or before `now` ends first.
    pub fn feed(&mut self, bytes: &[u8], now: Instant, out: &mut EventBatch) {
        let mut sink = Events::new(out, &mut self.osc99);
        self.term.feed(bytes, now, &mut sink);
    }

    /// When a synchronized update (mode 2026) started by the program is given up, if one is
    /// pending: 1 s after its latest begin, and at most 2 s after the first begin since a frame
    /// was last presentable. While it is pending, [`feed`](Self::feed) still applies output to
    /// the screen, but [`take_damage`](Self::take_damage) reports nothing, so clients keep the
    /// previous frame. A deadline at or before the caller's time is no longer pending: the next
    /// `feed` or `take_damage` ends it.
    ///
    /// The PTY reader waits for readability only until this deadline, then calls
    /// [`flush_sync`](Self::flush_sync) and signals damage, so a program that begins an update
    /// and goes quiet mid-frame is still shown.
    #[must_use]
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.term.sync_deadline()
    }

    /// How many times a synchronized update was released before its end; a reader that saw
    /// another value has a frame to show.
    #[must_use]
    pub fn sync_releases(&self) -> u64 {
        self.term.sync_releases()
    }

    /// Ends a pending synchronized update; the next [`take_damage`](Self::take_damage) reports
    /// the damage the update held (full only if that damage was). Call it when
    /// [`sync_deadline`](Self::sync_deadline) has passed. Does nothing if none is pending.
    pub fn flush_sync(&mut self) {
        self.term.flush_sync();
    }

    /// Resizes the terminal (each dimension clamped to at least 1). A pending synchronized update
    /// stays pending, with its deadline.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.term.resize(Size::new(cols, rows));
    }

    /// The viewport size as `(cols, rows)`.
    #[must_use]
    pub fn size(&self) -> (u16, u16) {
        let size = self.term.size();
        (size.cols(), size.rows())
    }

    /// Scrolls the viewport; positive moves back into history. The engine clamps it to the
    /// history held.
    pub fn scroll(&mut self, delta: i32) {
        self.term.scroll_viewport(i64::from(delta));
    }

    /// Scrolls the viewport so `at`'s row is visible: unchanged if it already is; otherwise `at`'s row goes to
    /// the viewport's middle row, clamped to the scrollback. `false` when `at` is gone or on the other screen.
    pub fn scroll_to(&mut self, at: Pos) -> bool {
        let Some(point) = self.term.locate(from_wire(at)) else {
            return false;
        };
        let offset = i64::try_from(self.term.viewport_offset()).unwrap_or(i64::MAX);
        let rows = i64::from(self.term.size().rows());
        let shown = point.row.saturating_add(offset);
        if !(0..rows).contains(&shown) {
            let want = (rows / 2).saturating_sub(point.row).max(0);
            self.term.scroll_viewport(want.saturating_sub(offset));
        }
        true
    }

    /// Scrolls the viewport to `offset` rows back from the live screen, clamped to the history held; 0 is the
    /// live screen, exactly as [`Self::scroll_to_bottom`] leaves it.
    pub fn scroll_to_offset(&mut self, offset: u32) {
        if offset == 0 {
            self.term.scroll_viewport_to_bottom();
            return;
        }
        let current = i64::try_from(self.term.viewport_offset()).unwrap_or(i64::MAX);
        self.term
            .scroll_viewport(i64::from(offset).saturating_sub(current));
    }

    /// Returns the viewport to the live screen.
    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_viewport_to_bottom();
    }

    /// Fills `rows` (cleared first) with the viewport rows that changed and resets damage.
    /// All rows are returned for [`DamageKind::Full`].
    ///
    /// While a synchronized update is pending it reports [`DamageKind::None`] and keeps the
    /// damage, viewport scrolls and resizes included, for the report after the update ends. An
    /// update whose deadline is at or before `now` ends here; one that ended that way owes one
    /// report, made even if a new update has begun since. A change to no cell (cursor shape or
    /// visibility, a mode) is a [`DamageKind::Partial`] with no rows.
    pub fn take_damage(&mut self, now: Instant, rows: &mut Vec<u16>) -> DamageKind {
        let report = self.term.take_damage(now, rows);
        if report.full {
            DamageKind::Full
        } else if report.cursor_or_modes || !rows.is_empty() {
            DamageKind::Partial
        } else {
            DamageKind::None
        }
    }

    /// Copies viewport `rows` into `out`, replacing its previous contents and reusing its pooled
    /// buffers; rows past the screen are skipped.
    pub fn snapshot_rows(&self, rows: &[u16], out: &mut RawRows) {
        out.clear();
        let styles = self.term.styles();
        for &r in rows {
            if let Some(row) = self.term.viewport_row(r) {
                out.next_row().fill(r, row, styles);
            }
        }
    }

    /// Cursor position (viewport-relative) and look. Hidden when the program hides it or the
    /// viewport is scrolled so that it is off screen; a scrolled viewport that still shows it
    /// keeps it visible. On the second cell of a wide char, it names the first.
    #[must_use]
    pub fn cursor(&self) -> CursorView {
        let cursor = self.term.cursor();
        let on_spacer = self
            .term
            .grid()
            .rows()
            .get(usize::from(cursor.row))
            .and_then(|row| row.cells().get(usize::from(cursor.col)))
            .is_some_and(|cell| cell.kind() == CellKind::Spacer);
        let col = if on_spacer {
            cursor.col.saturating_sub(1)
        } else {
            cursor.col
        };
        let row = u32::from(cursor.row).saturating_add(self.display_offset());
        let row = u16::try_from(row)
            .ok()
            .filter(|&r| r < self.term.size().rows());
        let mut view = CursorView::default();
        view.row = row.unwrap_or(0);
        view.col = col;
        view.visible = row.is_some() && cursor.visible;
        view.shape = shape_of(cursor.shape);
        view
    }

    /// Terminal modes the client needs for input encoding.
    #[must_use]
    pub fn modes(&self) -> Modes {
        modes_of(&self.term)
    }

    /// Lines the viewport is scrolled back from the bottom (0 = live).
    #[must_use]
    pub fn display_offset(&self) -> u32 {
        u32::try_from(self.term.viewport_offset()).unwrap_or(u32::MAX)
    }

    /// Scrollback lines currently stored.
    #[must_use]
    pub fn history(&self) -> u32 {
        u32::try_from(self.term.grid().history().len()).unwrap_or(u32::MAX)
    }
}
