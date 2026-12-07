//! [`TermState`]: one emulated terminal.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::{Config, LineDamageBounds, Term, TermDamage, TermMode};
use alacritty_terminal::vte::ansi::{CursorStyle, Processor};
use jetty_core::{ShellMark, StatusReport, TerminalNotification};
use jetty_protocol::{CursorView, Modes, MouseEvent};

use crate::encode::RawRows;
use crate::lines::{LineBase, LineTracker};
use crate::modes::{UNSET_SHAPE, modes_of, mouse_report, shape_of};
use crate::osc::{OscEvent, OscScanner, sanitize_title};
use crate::program_status::CAPABILITY_REPLY;

/// Something the terminal wants the server to act on, produced by [`TermState::feed`].
///
/// Alacritty events not listed here are deliberately ignored in this slice: clipboard
/// (OSC 52), colour queries and palette changes (OSC 4/10/11), text-area-size requests,
/// cursor blinking, mouse-cursor and wakeup notifications, and exit requests.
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

/// Collects alacritty events until the next drain.
#[derive(Clone, Default)]
struct Listener(Arc<Mutex<Vec<Event>>>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        if let Ok(mut q) = self.0.lock() {
            q.push(event);
        }
    }
}

/// One emulated terminal: screen, scrollback, modes and the byte-stream sniffers.
pub struct TermState {
    term: Term<Listener>,
    parser: Processor,
    osc: OscScanner,
    events: Arc<Mutex<Vec<Event>>>,
    scratch: Vec<Event>,
    /// Scanner events of the current `feed`, emitted after alacritty's; reused across feeds.
    osc_events: Vec<TermEvent>,
    /// End offsets of the OSC 7501 capability queries in the current `feed`; reused.
    query_ends: Vec<usize>,
    /// Something may have changed since the last `take_damage`.
    dirty: bool,
    /// The next damage report must be full (resize, viewport scroll).
    full: bool,
    /// Absolute line numbering; owns `term.selection` (see `lines`).
    lines: LineTracker,
}

/// Terminal size for alacritty.
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

impl Size {
    fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols: usize::from(cols.max(1)),
            rows: usize::from(rows.max(1)),
        }
    }
}

impl TermState {
    /// A blank terminal of `cols` x `rows` (each at least 1) keeping `scrollback` history lines.
    #[must_use]
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        let listener = Listener::default();
        let events = Arc::clone(&listener.0);
        let config = Config {
            scrolling_history: scrollback,
            // The parser never produces a hollow block, so it marks "the program chose no
            // shape" (`shape_of` turns it into `CursorShape::Unset`).
            default_cursor_style: CursorStyle {
                shape: UNSET_SHAPE,
                blinking: false,
            },
            ..Config::default()
        };
        let mut term = Term::new(config, &Size::new(cols, rows), listener);
        let lines = LineTracker::new(scrollback);
        lines.install(&mut term);
        Self {
            term,
            parser: Processor::new(),
            osc: OscScanner::new(),
            events,
            scratch: Vec::new(),
            osc_events: Vec::new(),
            query_ends: Vec::new(),
            dirty: true,
            full: true,
            lines,
        }
    }

    /// Parses `bytes` from the PTY and appends resulting [`TermEvent`]s to `events`.
    ///
    /// Query replies ([`TermEvent::PtyWrite`]) come in the byte order of their queries: the OSC
    /// 7501 capability reply must reach the program before the reply to a later `CSI c` (a
    /// program that sees the DA reply first decides the protocol is unsupported). So the
    /// scanner runs first, and when it found a capability query the parser advances in segments
    /// split just past each query, with the query's reply pushed between them. Other scanner
    /// events follow alacritty's, as before.
    pub fn feed(&mut self, bytes: &[u8], events: &mut Vec<TermEvent>) {
        let osc_events = &mut self.osc_events;
        let query_ends = &mut self.query_ends;
        self.osc.scan(bytes, |ev| match ev {
            OscEvent::StatusQuery { end } => query_ends.push(end),
            OscEvent::Cwd(cwd) => osc_events.push(TermEvent::Cwd(cwd)),
            OscEvent::Shell(mark) => osc_events.push(TermEvent::Shell(mark)),
            OscEvent::Status(report) => osc_events.push(TermEvent::ProgramStatus(report)),
            OscEvent::Notification(n) => osc_events.push(TermEvent::Notification(n)),
        });
        if self.query_ends.is_empty() {
            self.advance(bytes, events);
        } else {
            let mut ends = std::mem::take(&mut self.query_ends);
            let mut start = 0;
            for &end in &ends {
                self.advance(&bytes[start..end], events);
                events.push(TermEvent::PtyWrite(CAPABILITY_REPLY.to_vec()));
                start = end;
            }
            if start < bytes.len() {
                self.advance(&bytes[start..], events);
            }
            ends.clear();
            self.query_ends = ends;
        }
        events.append(&mut self.osc_events);
    }

    /// Runs `bytes` through the parser and appends alacritty's events to `events`.
    fn advance(&mut self, bytes: &[u8], events: &mut Vec<TermEvent>) {
        self.parser.advance(&mut self.term, bytes);
        self.lines.after_parse(&mut self.term);
        self.dirty = true;
        if let Ok(mut q) = self.events.lock() {
            std::mem::swap(&mut *q, &mut self.scratch);
        }
        for ev in self.scratch.drain(..) {
            match ev {
                Event::Title(t) => events.push(TermEvent::Title(sanitize_title(&t))),
                Event::ResetTitle => events.push(TermEvent::ResetTitle),
                Event::PtyWrite(s) => events.push(TermEvent::PtyWrite(s.into_bytes())),
                Event::Bell => events.push(TermEvent::Bell),
                _ => {}
            }
        }
    }

    /// When a synchronized update (mode 2026) started by the program must be given up, if one is
    /// pending. While it is pending, [`feed`](Self::feed) buffers output and the screen does not
    /// change.
    ///
    /// Contract: the PTY reader waits for readability only until this deadline, then calls
    /// [`flush_sync`](Self::flush_sync). Otherwise a program that begins an update and dies
    /// mid-frame would freeze the screen.
    #[must_use]
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// Ends a pending synchronized update, applying the buffered output. Call it when
    /// [`sync_deadline`](Self::sync_deadline) has passed. Does nothing if none is pending.
    pub fn flush_sync(&mut self) {
        self.parser.stop_sync(&mut self.term);
        self.lines.after_parse(&mut self.term);
        self.dirty = true;
    }

    /// Resizes the terminal (each dimension clamped to at least 1).
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let size = Size::new(cols, rows);
        self.lines.before_resize(&self.term, size.cols, size.rows);
        self.term.resize(size);
        self.lines.after_resize(&mut self.term);
        self.dirty = true;
        self.full = true;
    }

    /// The viewport size as `(cols, rows)`.
    #[must_use]
    pub fn size(&self) -> (u16, u16) {
        (
            u16::try_from(self.term.columns()).unwrap_or(u16::MAX),
            u16::try_from(self.term.screen_lines()).unwrap_or(u16::MAX),
        )
    }

    /// Scrolls the viewport; positive moves back into history. `delta` is
    /// clamped to ±(history + rows) first: anything beyond that scrolls no
    /// further, and alacritty adds it to the current offset unchecked.
    pub fn scroll(&mut self, delta: i32) {
        let reach = self.term.history_size() + self.term.screen_lines();
        let reach = i32::try_from(reach).unwrap_or(i32::MAX);
        self.scroll_by(Scroll::Delta(delta.clamp(-reach, reach)));
    }

    /// Returns the viewport to the live screen.
    pub fn scroll_to_bottom(&mut self) {
        self.scroll_by(Scroll::Bottom);
    }

    fn scroll_by(&mut self, scroll: Scroll) {
        let before = self.term.grid().display_offset();
        self.term.scroll_display(scroll);
        if self.term.grid().display_offset() != before {
            self.dirty = true;
            self.full = true;
        }
    }

    /// Fills `rows` (cleared first) with the viewport rows that changed and resets damage.
    /// All rows are returned for [`DamageKind::Full`].
    pub fn take_damage(&mut self, rows: &mut Vec<u16>) -> DamageKind {
        rows.clear();
        if !self.dirty {
            return DamageKind::None;
        }
        let screen = u16::try_from(self.term.screen_lines()).unwrap_or(u16::MAX);
        let full = matches!(self.term.damage(), TermDamage::Full) || self.full;
        let kind = if full {
            rows.extend(0..screen);
            DamageKind::Full
        } else if let TermDamage::Partial(it) = self.term.damage() {
            rows.extend(
                it.filter(LineDamageBounds::is_damaged)
                    .filter_map(|d| u16::try_from(d.line).ok())
                    .filter(|&l| l < screen),
            );
            if rows.is_empty() {
                DamageKind::None
            } else {
                DamageKind::Partial
            }
        } else {
            DamageKind::None
        };
        self.term.reset_damage();
        self.dirty = false;
        self.full = false;
        kind
    }

    /// Copies viewport `rows` into `out`, replacing its previous contents and reusing its pooled
    /// buffers; rows past the screen are skipped.
    pub fn snapshot_rows(&self, rows: &[u16], out: &mut RawRows) {
        let grid = self.term.grid();
        let offset = i32::try_from(grid.display_offset()).unwrap_or(i32::MAX);
        let screen = grid.screen_lines();
        let cols = grid.columns();
        out.clear();
        for &r in rows.iter().filter(|&&r| usize::from(r) < screen) {
            let line = &grid[Line(i32::from(r) - offset)];
            out.next_row().fill(r, (0..cols).map(|c| &line[Column(c)]));
        }
    }

    /// Cursor position (viewport-relative) and look. Hidden when the program hides it or the
    /// viewport is scrolled so that it is off screen.
    #[must_use]
    pub fn cursor(&self) -> CursorView {
        let grid = self.term.grid();
        let point = grid.cursor.point;
        let row = point.line.0 + i32::try_from(grid.display_offset()).unwrap_or(i32::MAX);
        let shape = shape_of(self.term.cursor_style().shape);
        let on_screen = usize::try_from(row).is_ok_and(|r| r < grid.screen_lines());
        let mut view = CursorView::default();
        view.row = u16::try_from(row).unwrap_or(0);
        view.col = u16::try_from(point.column.0).unwrap_or(0);
        view.visible =
            on_screen && shape.is_some() && self.term.mode().contains(TermMode::SHOW_CURSOR);
        view.shape = shape.unwrap_or_default();
        view
    }

    /// Terminal modes the client needs for input encoding.
    #[must_use]
    pub fn modes(&self) -> Modes {
        modes_of(*self.term.mode())
    }

    /// Lines the viewport is scrolled back from the bottom (0 = live).
    #[must_use]
    pub fn display_offset(&self) -> u32 {
        u32::try_from(self.term.grid().display_offset()).unwrap_or(u32::MAX)
    }

    /// Scrollback lines currently stored.
    #[must_use]
    pub fn history(&self) -> u32 {
        u32::try_from(self.term.history_size()).unwrap_or(u32::MAX)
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
        let bottom = u64::try_from(self.term.bottommost_line().0).unwrap_or(0);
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
        let (start, end) = if (start.0, start.1) <= (end.0, end.1) {
            (start, end)
        } else {
            (end, start)
        };
        let top = self.term.topmost_line().0;
        let bottom = self.term.bottommost_line().0;
        let last_col = self.term.columns().saturating_sub(1);
        let point = |(line, col): (i32, u16), col_override: Option<usize>| {
            Point::new(
                Line(line.clamp(top, bottom)),
                Column(col_override.unwrap_or(usize::from(col)).min(last_col)),
            )
        };
        if !block {
            return self
                .term
                .bounds_to_string(point(start, None), point(end, None));
        }
        let (left, right) = (start.1.min(end.1), start.1.max(end.1));
        let first = point(start, None).line.0;
        let last = point(end, None).line.0;
        let lines: Vec<String> = (first..=last)
            .map(|l| {
                self.term.bounds_to_string(
                    Point::new(Line(l), Column(usize::from(left).min(last_col))),
                    Point::new(Line(l), Column(usize::from(right).min(last_col))),
                )
            })
            .collect();
        lines.join("\n")
    }

    /// Encodes a mouse event the way the program asked for (SGR when enabled, else X10), or
    /// `None` when mouse reporting is off or the event kind is not reported in the current mode.
    #[must_use]
    pub fn mouse_report(&self, ev: &MouseEvent) -> Option<Vec<u8>> {
        mouse_report(*self.term.mode(), *ev)
    }
}
