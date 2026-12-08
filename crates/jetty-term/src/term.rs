//! [`TermState`]: one emulated terminal.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use jetty_core::{ShellMark, StatusReport, TerminalNotification};
use jetty_protocol::{CursorView, Modes, MouseEvent};
use rio_vt::ansi::mode::{NamedPrivateMode, PrivateMode};
use rio_vt::crosswords::grid::{Dimensions, Scroll};
use rio_vt::crosswords::pos::{Column, Line, Pos};
use rio_vt::crosswords::square::Wide;
use rio_vt::crosswords::{Crosswords, CrosswordsSize, Mode, TermDamage};
use rio_vt::event::{EventListener, RioEvent, WindowId};
use rio_vt::performer::handler::{Handler, Processor};

use crate::encode::RawRows;
use crate::events::sanitize_title;
use crate::lines::{LineBase, LineTracker};
use crate::modes::{UNSET_SHAPE, modes_of, mouse_report, shape_of};
use crate::osc::{OscEvent, OscScanner};
use crate::program_status::CAPABILITY_REPLY;

/// Something the terminal wants the server to act on, produced by [`TermState::feed`].
///
/// rio-vt events not listed here are deliberately ignored in this slice: clipboard (OSC 52),
/// colour queries and palette changes (OSC 4/10/11), size requests, cursor blinking, mouse
/// cursor, Rio-app actions, progress, program status, notifications and command-finished.
/// OSC 7, 133/633, 7501, 9, 99 and 777 come from Jetty's own scanner (`osc`), not rio-vt.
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

/// Collects the rio-vt events Jetty acts on, already mapped, until the next drain.
#[derive(Clone, Default)]
struct Listener(Arc<Mutex<Vec<TermEvent>>>);

impl EventListener for Listener {
    fn send_event(&self, event: RioEvent, _id: WindowId) {
        let ev = match event {
            // rio-vt reports a reset (`ESC c`) and an empty OSC 0/2 as an empty title; like kitty
            // and WezTerm, Jetty treats it as a reset to the default title.
            RioEvent::Title(_, t) if t.is_empty() => TermEvent::ResetTitle,
            RioEvent::Title(_, t) => TermEvent::Title(sanitize_title(&t)),
            RioEvent::ResetTitle => TermEvent::ResetTitle,
            RioEvent::PtyWrite(_, s) => match reply_alacritty_sent(s) {
                Some(reply) => TermEvent::PtyWrite(reply),
                None => return,
            },
            RioEvent::Bell(_) => TermEvent::Bell,
            _ => return,
        };
        if let Ok(mut q) = self.0.lock() {
            q.push(ev);
        }
    }
}

/// Jetty's DA1 reply: alacritty's (VT102). rio-vt's advertises sixel and OSC 52, which Jetty
/// does not support.
const DA1_REPLY: &[u8] = b"\x1b[?6c";

/// `s` as a query reply Jetty sends, or `None` to drop it. Only the reply kinds
/// `alacritty_terminal` 0.26 sent are allowed, so a new rio-vt reply stays unsent until judged:
/// - DA1 (`CSI c`): rewritten to [`DA1_REPLY`];
/// - DA2 (`CSI > c`): `ESC [ > … c`, with the engine's version;
/// - DSR 5 (`CSI 5 n`): `ESC [ 0 n`;
/// - CPR (`CSI 6 n`): `ESC [ row ; col R`;
/// - DECRQM (`CSI ? Ps $ p`, `CSI Ps $ p`): `ESC [ ? Ps ; state $ y`, `ESC [ Ps ; state $ y`;
/// - text area size in cells (`CSI 18 t`): `ESC [ 8 ; rows ; cols t`.
///
/// Dropped among others: the kitty keyboard reply (until #108), kitty graphics and XTSMGRAPHICS
/// replies (until #56), XTVERSION and XTGETTCAP (they name Rio; Jetty will answer as itself
/// later), and the cell size in pixels (`CSI 16 t`, which rio-vt answers with 0x0).
fn reply_alacritty_sent(s: String) -> Option<Vec<u8>> {
    let params = |prefix: &str, end: &str| {
        s.strip_prefix(prefix)
            .and_then(|r| r.strip_suffix(end))
            .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit() || b == b';'))
    };
    if params("\x1b[?", "c") {
        return Some(DA1_REPLY.to_vec());
    }
    let allowed = params("\x1b[>", "c")
        || s == "\x1b[0n"
        || params("\x1b[", "R")
        || params("\x1b[?", "$y")
        || params("\x1b[", "$y")
        || params("\x1b[8;", "t");
    allowed.then(|| s.into_bytes())
}

/// One emulated terminal: screen, scrollback, modes and the byte-stream sniffers.
pub struct TermState {
    term: Crosswords<Listener>,
    parser: Processor,
    osc: OscScanner,
    /// The listener's queue, drained after every parse.
    events: Arc<Mutex<Vec<TermEvent>>>,
    /// Scanner events of the current `feed`, emitted after rio-vt's; reused across feeds.
    osc_events: Vec<TermEvent>,
    /// End offsets of the OSC 7501 capability queries in the current `feed`; reused.
    query_ends: Vec<usize>,
    /// Something may have changed since the last `take_damage`.
    dirty: bool,
    /// The next damage report must be full (resize, viewport scroll, synchronized update end).
    full: bool,
    /// Absolute line numbering (see `lines`).
    lines: LineTracker,
}

/// Terminal size for rio-vt, each dimension at least 1.
fn size(cols: u16, rows: u16) -> CrosswordsSize {
    CrosswordsSize::new(usize::from(cols.max(1)), usize::from(rows.max(1)))
}

impl TermState {
    /// A blank terminal of `cols` x `rows` (each at least 1) keeping `scrollback` history lines.
    #[must_use]
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        let listener = Listener::default();
        let events = Arc::clone(&listener.0);
        let mut term = Crosswords::new(
            size(cols, rows),
            UNSET_SHAPE,
            listener,
            WindowId::from(0),
            0,
            scrollback,
        );
        // Mode 2027 stays off until a program asks for it (ADR-0018 decision 2).
        term.set_grapheme_clustering(false);
        Self {
            term,
            parser: Processor::default(),
            osc: OscScanner::new(),
            events,
            osc_events: Vec::new(),
            query_ends: Vec::new(),
            dirty: true,
            full: true,
            lines: LineTracker::new(),
        }
    }

    /// Parses `bytes` from the PTY and appends resulting [`TermEvent`]s to `events`.
    ///
    /// Query replies ([`TermEvent::PtyWrite`]) come in the byte order of their queries: the OSC
    /// 7501 capability reply must reach the program before the reply to a later `CSI c` (a
    /// program that sees the DA reply first decides the protocol is unsupported). So the
    /// scanner runs first, and when it found a capability query the parser advances in segments
    /// split just past each query, with the query's reply pushed between them. Other scanner
    /// events follow rio-vt's, as before.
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

    /// Runs `bytes` through the parser and appends rio-vt's events to `events`.
    fn advance(&mut self, bytes: &[u8], events: &mut Vec<TermEvent>) {
        self.parser.advance(&mut self.term, bytes);
        self.lines.after_parse(&self.term);
        self.dirty = true;
        if let Ok(mut q) = self.events.lock() {
            events.append(&mut q);
        }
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
        self.term.sync_update_deadline()
    }

    /// Ends a pending synchronized update; the next [`take_damage`](Self::take_damage) is
    /// full. Call it when [`sync_deadline`](Self::sync_deadline) has passed. Does nothing if
    /// none is pending.
    pub fn flush_sync(&mut self) {
        if self.term.synchronized_output() {
            self.term.end_sync_update();
            self.dirty = true;
            self.full = true;
        }
    }

    /// Resizes the terminal (each dimension clamped to at least 1).
    ///
    /// rio-vt ends a pending synchronized update on resize; Jetty keeps it, with its deadline,
    /// until the program ends it or [`flush_sync`](Self::flush_sync) gives it up, so a resize
    /// does not publish a half-drawn frame.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let size = size(cols, rows);
        let sync = self
            .term
            .sync_update_started
            .filter(|_| self.term.synchronized_output());
        self.lines
            .before_resize(&self.term, size.columns, size.screen_lines);
        self.term.resize(size);
        // rio-vt's resize ends a pending synchronized update (crosswords/mod.rs:885): its own
        // renderer redraws then. Jetty holds the previous frame until the program ends the update
        // or its deadline passes (D3), so it restores the update with its original start time.
        // Only an update pending before the resize is restored; none is started.
        if let Some(started) = sync {
            self.term
                .set_private_mode(PrivateMode::Named(NamedPrivateMode::SyncUpdate));
            self.term.sync_update_started = Some(started);
        }
        self.lines.after_resize(&self.term);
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
    /// further, and rio-vt adds it to the current offset as an unchecked `i32`.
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
        let before = self.term.display_offset();
        self.term.scroll_display(scroll);
        if self.term.display_offset() != before {
            self.dirty = true;
            self.full = true;
        }
    }

    /// Fills `rows` (cleared first) with the viewport rows that changed and resets damage.
    /// All rows are returned for [`DamageKind::Full`].
    ///
    /// While a synchronized update is pending it reports [`DamageKind::None`] and keeps the
    /// damage, viewport scrolls and resizes included, for the report after the update ends.
    pub fn take_damage(&mut self, rows: &mut Vec<u16>) -> DamageKind {
        rows.clear();
        if !self.dirty || self.term.synchronized_output() {
            return DamageKind::None;
        }
        let screen = u16::try_from(self.term.screen_lines()).unwrap_or(u16::MAX);
        let grid = &self.term.grid;
        let cursor_row = usize::try_from(grid.cursor.pos.row.0)
            .ok()
            .and_then(|r| u16::try_from(r + grid.display_offset()).ok())
            .filter(|&r| r < screen);
        let full = matches!(self.term.damage(), TermDamage::Full) || self.full;
        let kind = if full {
            rows.extend(0..screen);
            DamageKind::Full
        } else if let TermDamage::Partial(it) = self.term.damage() {
            rows.extend(
                it.filter_map(|d| u16::try_from(d.line).ok())
                    .filter(|&l| l < screen),
            );
            // The cursor's row is always damaged, as alacritty did: a change to no cell (cursor
            // shape or visibility, a mode) reaches clients only through it. rio-vt leaves this
            // out (crosswords/mod.rs:645-646, commented out).
            if let Some(r) = cursor_row
                && let Err(at) = rows.binary_search(&r)
            {
                rows.insert(at, r);
            }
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
        let grid = &self.term.grid;
        let offset = i32::try_from(grid.display_offset()).unwrap_or(i32::MAX);
        let screen = grid.screen_lines();
        out.clear();
        for &r in rows.iter().filter(|&&r| usize::from(r) < screen) {
            out.next_row()
                .fill(r, grid, &grid[Line(i32::from(r) - offset)]);
        }
    }

    /// Cursor position (viewport-relative) and look. Hidden when the program hides it or the
    /// viewport is scrolled so that it is off screen; a scrolled viewport that still shows it
    /// keeps it visible. On the second cell of a wide char, it names the first.
    ///
    /// Reads the grid's cursor rather than `Crosswords::cursor()`, which hides the cursor on
    /// any scrolled viewport.
    #[must_use]
    pub fn cursor(&self) -> CursorView {
        let grid = &self.term.grid;
        let pos = grid.cursor.pos;
        let row = pos.row.0 + i32::try_from(grid.display_offset()).unwrap_or(i32::MAX);
        let on_spacer = grid[pos.row]
            .inner
            .get(pos.col.0)
            .is_some_and(|sq| sq.wide() == Wide::Spacer);
        let col = if on_spacer {
            pos.col.0.saturating_sub(1)
        } else {
            pos.col.0
        };
        let on_screen = usize::try_from(row).is_ok_and(|r| r < grid.screen_lines());
        let mut view = CursorView::default();
        view.row = u16::try_from(row).unwrap_or(0);
        view.col = u16::try_from(col).unwrap_or(0);
        view.visible = on_screen && self.term.mode().contains(Mode::SHOW_CURSOR);
        view.shape = shape_of(self.term.cursor_shape);
        view
    }

    /// Terminal modes the client needs for input encoding.
    #[must_use]
    pub fn modes(&self) -> Modes {
        modes_of(self.term.mode())
    }

    /// Lines the viewport is scrolled back from the bottom (0 = live).
    #[must_use]
    pub fn display_offset(&self) -> u32 {
        u32::try_from(self.term.display_offset()).unwrap_or(u32::MAX)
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
        let point = |(line, col): (i32, u16)| {
            Pos::new(
                Line(line.clamp(top, bottom)),
                Column(usize::from(col).min(last_col)),
            )
        };
        if !block {
            return self.term.bounds_to_string(point(start), point(end));
        }
        let (left, right) = (start.1.min(end.1), start.1.max(end.1));
        let first = point(start).row.0;
        let last = point(end).row.0;
        let lines: Vec<String> = (first..=last)
            .map(|l| {
                self.term.bounds_to_string(
                    Pos::new(Line(l), Column(usize::from(left).min(last_col))),
                    Pos::new(Line(l), Column(usize::from(right).min(last_col))),
                )
            })
            .collect();
        lines.join("\n")
    }

    /// Encodes a mouse event the way the program asked for (SGR when enabled, else X10), or
    /// `None` when mouse reporting is off or the event kind is not reported in the current mode.
    #[must_use]
    pub fn mouse_report(&self, ev: &MouseEvent) -> Option<Vec<u8>> {
        mouse_report(self.term.mode(), *ev)
    }
}
