//! [`TermState`]: one emulated terminal.

use std::time::Instant;

use jetty_core::{ShellMark, StatusReport, TerminalNotification};
use jetty_protocol::{CursorView, Modes, MouseEvent};
use jetty_vt::{CellKind, Point, Size, TextProgress, TextShape};

use crate::encode::RawRows;
use crate::events::Events;
use crate::lines::{LineBase, LineNumbers};
use crate::modes::{modes_of, shape_of};
use crate::notify::Osc99;
use crate::policy::engine_config;
use crate::wire;

/// The rows one [`jetty_vt::Terminal::text`] call may visit.
const TEXT_ROWS_PER_CALL: usize = 1024;

/// Whether the kitty keyboard protocol is on for a new terminal. It stays off, so programs keep
/// seeing a terminal without it, until the host setting that turns it on exists (design §5.1).
const KITTY_DEFAULT: bool = false;

/// Something the terminal wants the server to act on, produced by [`TermState::feed`].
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
    /// OSC 7 working-directory report.
    Cwd(String),
    /// Bytes the terminal wants written back to the PTY (query replies).
    PtyWrite(Vec<u8>),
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
    lines: LineNumbers,
}

impl TermState {
    /// A blank terminal of `cols` x `rows` (each at least 1) keeping `scrollback` history lines.
    #[must_use]
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        let term = jetty_vt::Terminal::new(engine_config(cols, rows, scrollback, KITTY_DEFAULT));
        let lines = LineNumbers::new(&term);
        Self {
            term,
            osc99: Osc99::default(),
            lines,
        }
    }

    /// Parses `bytes` from the PTY and appends resulting [`TermEvent`]s to `events`, in the byte
    /// order of what caused them (a query's reply stays between the sequences around it).
    pub fn feed(&mut self, bytes: &[u8], events: &mut Vec<TermEvent>) {
        let mut sink = Events::new(events, &mut self.osc99);
        self.term.feed(bytes, Instant::now(), &mut sink);
        self.lines.refresh(&self.term);
    }

    /// When a synchronized update (mode 2026) started by the program must be given up, if one is
    /// pending. While it is pending, [`feed`](Self::feed) still applies output to the screen, but
    /// [`take_damage`](Self::take_damage) reports nothing, so clients keep the previous frame.
    ///
    /// Contract: the PTY reader waits for readability only until this deadline, then calls
    /// [`flush_sync`](Self::flush_sync). Otherwise a program that begins an update and dies
    /// mid-frame would freeze the screen.
    #[must_use]
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.term.sync_deadline()
    }

    /// Ends a pending synchronized update; the next [`take_damage`](Self::take_damage) is
    /// full. Call it when [`sync_deadline`](Self::sync_deadline) has passed. Does nothing if
    /// none is pending.
    pub fn flush_sync(&mut self) {
        self.term.flush_sync();
    }

    /// Resizes the terminal (each dimension clamped to at least 1). A pending synchronized update
    /// stays pending, with its deadline.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let note = self.lines.before_resize(&self.term);
        self.term.resize(Size::new(cols, rows));
        self.lines.after_resize(&self.term, note);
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

    /// Returns the viewport to the live screen.
    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_viewport_to_bottom();
    }

    /// Fills `rows` (cleared first) with the viewport rows that changed and resets damage.
    /// All rows are returned for [`DamageKind::Full`].
    ///
    /// While a synchronized update is pending it reports [`DamageKind::None`] and keeps the
    /// damage, viewport scrolls and resizes included, for the report after the update ends. A
    /// change to no cell (cursor shape or visibility, a mode) is a [`DamageKind::Partial`] with no
    /// rows.
    pub fn take_damage(&mut self, rows: &mut Vec<u16>) -> DamageKind {
        let report = self.term.take_damage(rows);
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

    /// Where absolute line numbers stand; see [`LineBase`].
    #[must_use]
    pub fn line_base(&self) -> LineBase {
        self.lines.base()
    }

    /// Text between absolute positions; `None` if `epoch` is not current or
    /// `start` is older than the oldest line held.
    ///
    /// Positions are `(absolute line, column)` (see [`LineBase`]); endpoints are normalised
    /// first. `None` too if `start` is below the bottom of the live screen (a shrink dropped those
    /// rows); `end` is clamped, as in [`text_between`](Self::text_between).
    #[must_use]
    pub fn text_between_abs(
        &self,
        epoch: u32,
        start: (u64, u16),
        end: (u64, u16),
        block: bool,
    ) -> Option<String> {
        let base = self.lines.base();
        if epoch != base.epoch {
            return None;
        }
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let oldest = base.scrolled.checked_sub(u64::from(self.history()));
        if oldest.is_some_and(|oldest| start.0 < oldest) {
            return None;
        }
        let bottom = u64::from(self.term.size().rows()) - 1;
        if start.0 > base.scrolled.saturating_add(bottom) {
            return None;
        }
        // Live-relative; anything past the bottom is clamped by `text_between`.
        let rel = |line: u64| {
            let l = i128::from(line) - i128::from(base.scrolled);
            i32::try_from(l).unwrap_or(if l < 0 { i32::MIN } else { i32::MAX })
        };
        Some(self.text_between((rel(start.0), start.1), (rel(end.0), end.1), block))
    }

    /// Text between two `(line, column)` positions. Lines are live-relative: 0 is the top row of
    /// the live screen and negative lines are history, whatever the viewport is scrolled to (a
    /// viewport row `r` is line `r - display_offset`). So a client never needs the current
    /// display offset to name text. Endpoints are normalised and clamped to the buffer. `block`
    /// selects a rectangle instead of a stream.
    #[must_use]
    pub fn text_between(&self, start: (i32, u16), end: (i32, u16), block: bool) -> String {
        let shape = if block {
            TextShape::Block
        } else {
            TextShape::Stream
        };
        let mut out = String::new();
        let (Some(from), Some(to)) = (self.position(start), self.position(end)) else {
            return out;
        };
        let (mut from, mut to) = (from, to);
        // A stale position cannot occur under `&self`; an error ends the extraction.
        while let Ok(TextProgress::More {
            from: next,
            to: last,
        }) = self
            .term
            .text(from, to, shape, TEXT_ROWS_PER_CALL, &mut out)
        {
            (from, to) = (next, last);
        }
        out
    }

    /// The position of a live-relative `(line, column)`, clamped to the buffer.
    fn position(&self, (line, col): (i32, u16)) -> Option<jetty_vt::Position> {
        let oldest = -i64::try_from(self.term.grid().history().len()).unwrap_or(i64::MAX);
        let row = i64::from(line).clamp(oldest, i64::from(self.term.size().rows()) - 1);
        let col = col.min(self.term.size().cols() - 1);
        self.term.position_at(Point { row, col })
    }

    /// Encodes a mouse event the way the program asked for (SGR when enabled, else X10), or
    /// `None` when mouse reporting is off, the event kind is not reported in the current mode or
    /// the wire names a button the engine has none for.
    #[must_use]
    pub fn mouse_report(&self, ev: &MouseEvent) -> Option<Vec<u8>> {
        let event = wire::mouse_event(*ev)?;
        let mut out = Vec::new();
        self.term.encode_mouse(&event, &mut out);
        (!out.is_empty()).then_some(out)
    }
}
