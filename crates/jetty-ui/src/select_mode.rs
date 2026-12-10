//! Select mode's model (pure, tested): a keyboard cursor over a terminal's
//! text that moves, extends a selection and copies it (Windows Terminal's
//! mark mode keys).
//!
//! The cursor and the selection's anchor are [`Pos`]itions, so they stay on
//! their text while output streams and across a resize. Left, Right, Home,
//! End and the word moves work on the cursor's viewport row (word moves go on
//! to the neighbouring visible rows of the same logical line). Up, Down, Page
//! Up and Page Down move by viewport rows.
//!
//! # Moves past the viewport
//! Rows the viewport does not show are owed: counted from the cursor's text,
//! so output and scrolling never change what they mean. The model asks for
//! the scroll still needed, computed from the latest view
//! ([`MarkOutcome::Scroll`]), with at most one scroll in flight. A scroll has
//! landed (or was lost) once a view shows the viewport moved off the place
//! it was asked from; [`MarkMode::on_view`] then applies the owed rows, or
//! asks for what is still needed. Moving up stops at the oldest text; moving
//! down stops at the live bottom. A key pressed while the cursor is off screen
//! (output pushed it away) first brings its text back
//! ([`MarkOutcome::Reveal`]) and is applied once a view shows it. Keys
//! pressed while a scroll or reveal is in flight wait and apply in the order
//! pressed, up to [`MAX_QUEUED_MOVES`] (the newest past it are dropped). A
//! copy asked for while moves are owed waits for them (later moves are
//! ignored).
//!
//! A scroll or reveal that no view shows within [`SETTLE_SECS`] (it was lost,
//! or the wheel undid it) expires: the waiting moves apply in order, each
//! move of rows going as far as the current view allows (the rest are
//! dropped), and a waiting copy goes ahead with the selection as it stands.
//! A wheel scroll by the user settles a pending one the same way at once.
//! The app supplies the time (`now`, in seconds) and asks for a frame at
//! [`MarkMode::deadline`].
//!
//! Every key, `Text`, `Paste` and IME event goes to the mode while it is on:
//! none reaches a terminal.

use egui::{Event, Key, Modifiers};
use jetty_config::{Action, Chord};
use jetty_protocol::{DecodedCell, Pos, TerminalId};

use crate::selection::{SelKind, Selection};
use crate::shortcuts::match_action;
use crate::term_view::{cell_of, cell_pos, pos_at};

/// How long a scroll or reveal may go unseen before it expires, in seconds.
pub const SETTLE_SECS: f64 = 0.25;

/// The most moves held while a scroll or reveal is in flight (rows pressed
/// back to back, with Shift held alike, count as one). A move pressed past
/// it is dropped, and so is every move after it until the held moves are
/// done: the newest go, so what applies is always the first moves pressed,
/// in order.
pub const MAX_QUEUED_MOVES: usize = 8;

/// What the model needs from a terminal's view: its viewport geometry and
/// its cells (borrowed, so building one allocates nothing).
#[derive(Clone, Copy, Debug)]
pub struct MarkView<'a> {
    /// The position of every viewport row's first cell, top to bottom.
    pub row_starts: &'a [Pos],
    /// Columns.
    pub cols: u16,
    /// The viewport's cells, row-major (`row_starts.len() * cols` of them).
    pub cells: &'a [DecodedCell],
    /// Rows scrolled back from the live bottom (0 = live).
    pub display_offset: u32,
    /// Rows of scrollback above the live screen.
    pub history: u32,
    /// The oldest position the terminal still holds.
    pub oldest: Pos,
    /// The characters besides letters and digits that belong to a word
    /// (`[selection] word_chars`, the set the server's word spans use).
    pub word_chars: &'a str,
}

impl MarkView<'_> {
    /// Viewport rows (the row starts the view has cells for).
    fn rows(&self) -> u16 {
        let with_cells = if self.cols == 0 {
            0
        } else {
            self.cells.len() / usize::from(self.cols)
        };
        u16::try_from(self.row_starts.len().min(with_cells)).unwrap_or(u16::MAX)
    }

    /// The cell at (`row`, `col`).
    fn cell(&self, row: u16, col: u16) -> Option<&DecodedCell> {
        self.cells
            .get(usize::from(row) * usize::from(self.cols) + usize::from(col))
    }

    /// Rows of history above the viewport.
    fn up_room(&self) -> u32 {
        self.history.saturating_sub(self.display_offset)
    }
}

/// What a key needs besides the view: the shortcuts (the copy and select
/// mode chords act in the mode too) and the time.
#[derive(Clone, Copy, Debug)]
pub struct MarkInput<'a> {
    /// The configured shortcuts.
    pub bindings: &'a [(Chord, Action)],
    /// The terminal's view.
    pub view: MarkView<'a>,
    /// The time now, in seconds (egui's input time).
    pub now: f64,
}

/// What an input event or a new view did in select mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkOutcome {
    /// The cursor or the selection may have moved (show the selection).
    Moved,
    /// The viewport must scroll by this many rows (positive is back into
    /// history) for an owed move: send `ClientMsg::Scroll`.
    Scroll(i32),
    /// The cursor's text is off screen and a move waits for it: send
    /// `ClientMsg::ScrollTo` for this position.
    Reveal(Pos),
    /// Copy this selection to the clipboard and leave the mode.
    Copy(Selection),
    /// Leave the mode.
    Exit,
    /// The mode took the event; nothing changed.
    Consumed,
}

/// A cursor move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
    /// Viewport rows down (negative: up).
    Rows(i32),
}

/// A move as pressed: the motion and whether Shift extended the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Move {
    motion: Motion,
    extend: bool,
}

/// The moves waiting for the viewport, oldest first, at most
/// [`MAX_QUEUED_MOVES`] (fixed capacity: pressing keys allocates nothing).
/// Once a press is dropped, every later press is too until the queue
/// empties, so what applies is always the first moves pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MoveQueue {
    moves: [Move; MAX_QUEUED_MOVES],
    len: usize,
    /// A press was dropped since the queue was last empty.
    overflowed: bool,
}

impl MoveQueue {
    const EMPTY: Self = Self {
        moves: [Move {
            motion: Motion::Rows(0),
            extend: false,
        }; MAX_QUEUED_MOVES],
        len: 0,
        overflowed: false,
    };

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn front(&self) -> Option<Move> {
        self.moves[..self.len].first().copied()
    }

    /// Adds `m` behind the others; rows join the rows pressed just before
    /// them alike (Shift held or not). False, and `m` dropped, when full or
    /// when an earlier press was dropped (a join included).
    fn push(&mut self, m: Move) -> bool {
        if self.overflowed {
            return false;
        }
        if let (Motion::Rows(n), Some(last)) = (m.motion, self.moves[..self.len].last_mut())
            && let Motion::Rows(prev) = last.motion
            && last.extend == m.extend
        {
            last.motion = Motion::Rows(prev.saturating_add(n));
            return true;
        }
        let Some(slot) = self.moves.get_mut(self.len) else {
            self.overflowed = true;
            return false;
        };
        *slot = m;
        self.len += 1;
        true
    }

    /// Replaces the first move's rows (clamped to what can still be moved).
    fn set_front_rows(&mut self, n: i32) {
        if let Some(first) = self.moves[..self.len].first_mut() {
            first.motion = Motion::Rows(n);
        }
    }

    fn pop_front(&mut self) -> Option<Move> {
        let first = self.front()?;
        self.moves[..self.len].rotate_left(1);
        self.len -= 1;
        if self.len == 0 {
            self.overflowed = false;
        }
        Some(first)
    }

    fn clear(&mut self) {
        self.len = 0;
        self.overflowed = false;
    }
}

/// A scroll asked for and not yet seen in a view: where the viewport was
/// when it was asked, and when it expires.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Flight {
    /// Rows asked for (positive: back into history).
    rows: i32,
    /// The viewport's first row start then.
    top: Option<Pos>,
    /// Its display offset then.
    display_offset: u32,
    /// When it expires unseen.
    deadline: f64,
}

impl Flight {
    /// Whether `v` shows the scroll landed, or that it never will. Output
    /// cannot fake a landing: at the live bottom it leaves the offset at 0
    /// (an upward scroll from there makes it positive), and a scrolled-back
    /// viewport stays on the text at its top. A viewport moved by the wheel
    /// counts as landed, so the owed rows are measured afresh.
    fn settled(&self, v: &MarkView<'_>) -> bool {
        let moved = if self.display_offset == 0 {
            v.display_offset > 0
        } else {
            v.row_starts.first().copied() != self.top
        };
        let no_room = if self.rows > 0 {
            v.up_room() == 0
        } else {
            v.display_offset == 0
        };
        moved || no_room
    }
}

/// Select mode on one terminal.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkMode {
    /// The terminal.
    pub term: TerminalId,
    /// The keyboard cursor.
    pub cursor: Pos,
    /// Where the selection started, while Shift extends one.
    pub anchor: Option<Pos>,
    /// The moves waiting for the viewport, applied in the order pressed.
    /// A first move of rows counts them from the cursor's text (negative:
    /// up).
    queued: MoveQueue,
    /// Copy once the owed moves are done.
    copy_queued: bool,
    /// The scroll asked for and not yet seen.
    flight: Option<Flight>,
    /// A reveal of the cursor was asked for and the cursor is not yet seen:
    /// when it expires.
    revealing: Option<f64>,
}

/// Where select mode starts in a view: the terminal cursor's cell when it is
/// shown in the viewport, else the last viewport row's start. `None` for a
/// view with no rows.
#[must_use]
pub fn start_pos(row_starts: &[Pos], cols: u16, cursor: Option<(u16, u16)>) -> Option<Pos> {
    cursor
        .and_then(|(row, col)| pos_at(row_starts, cols, row, col))
        .or_else(|| row_starts.last().copied())
}

/// Whether `cell` belongs to a word: a letter or digit, or one of
/// `word_chars` (the rule the server's word spans use).
fn is_word_cell(cell: &DecodedCell, word_chars: &str) -> bool {
    cell.text
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || word_chars.contains(c))
}

impl MarkMode {
    /// Select mode on `term` with its cursor at `at` and no selection.
    #[must_use]
    pub fn new(term: TerminalId, at: Pos) -> Self {
        Self {
            term,
            cursor: at,
            anchor: None,
            queued: MoveQueue::EMPTY,
            copy_queued: false,
            flight: None,
            revealing: None,
        }
    }

    /// The selection: anchor to cursor while Shift extended one.
    #[must_use]
    pub fn selection(&self) -> Option<Selection> {
        self.anchor.map(|anchor| Selection {
            term: self.term,
            anchor,
            head: self.cursor,
            kind: SelKind::Cell,
            word: None,
        })
    }

    /// What Enter copies: the selection, or the cursor's cell.
    #[must_use]
    pub fn copy_selection(&self) -> Selection {
        self.selection()
            .unwrap_or_else(|| Selection::new(self.term, self.cursor))
    }

    /// Whether the cursor's text is gone from `view`: the screen switched,
    /// or the text was evicted (older than `oldest`).
    #[must_use]
    pub fn text_gone(&self, view: &MarkView<'_>) -> bool {
        view.row_starts
            .first()
            .is_some_and(|s| s.screen != self.cursor.screen)
            || self.cursor < view.oldest
    }

    /// Reads one input event. Arrows move; Ctrl+Left/Right move by
    /// word; Page Up/Down move a page; Home/End go to the row's ends; Shift
    /// with any of these extends the selection, and a move without Shift
    /// drops it. Enter or the copy chord copies (once owed moves are done);
    /// Esc or the select mode chord leaves. Every other event is consumed.
    pub fn key(&mut self, ev: &Event, input: &MarkInput<'_>) -> MarkOutcome {
        let Event::Key {
            key,
            physical_key,
            pressed: true,
            modifiers,
            ..
        } = ev
        else {
            return MarkOutcome::Consumed;
        };
        let (key, mods) = (*key, *modifiers);
        let v = &input.view;
        if let Some(copy @ MarkOutcome::Copy(_)) = self.settle(v, input.now) {
            return copy;
        }
        let action = match_action(input.bindings, key, *physical_key, mods);
        let plain = !mods.ctrl && !mods.alt && !mods.mac_cmd;
        if action == Some(Action::Copy) || (key == Key::Enter && plain) {
            if self.pending() {
                self.copy_queued = true;
                return MarkOutcome::Consumed;
            }
            return MarkOutcome::Copy(self.copy_selection());
        }
        if action == Some(Action::SelectMode) || (key == Key::Escape && plain) {
            return MarkOutcome::Exit;
        }
        let Some(m) = motion(key, mods, v.rows()) else {
            return MarkOutcome::Consumed;
        };
        // A copy is waiting: it copies what was asked for, not later moves.
        if self.copy_queued {
            return MarkOutcome::Consumed;
        }
        // Past the bound the newest are dropped (see `MAX_QUEUED_MOVES`).
        if !self.queued.push(Move {
            motion: m,
            extend: mods.shift,
        }) {
            return MarkOutcome::Consumed;
        }
        // A move that waits may still have changed the selection's anchor.
        match self.advance(v, input.now) {
            MarkOutcome::Consumed => MarkOutcome::Moved,
            outcome => outcome,
        }
    }

    /// Takes a new view of the terminal at time `now`: settles a scroll it
    /// shows landed (or one that expired), then applies what is owed, or
    /// asks for the scroll or reveal still needed.
    pub fn on_view(&mut self, view: &MarkView<'_>, now: f64) -> MarkOutcome {
        if let Some(outcome) = self.settle(view, now) {
            return outcome;
        }
        if !self.pending() && !self.copy_queued {
            return MarkOutcome::Consumed;
        }
        self.advance(view, now)
    }

    /// Checks the time with no input or update: a scroll or reveal past its
    /// deadline expires (see the module docs). `Consumed` when nothing
    /// changed.
    pub fn tick(&mut self, view: &MarkView<'_>, now: f64) -> MarkOutcome {
        self.settle(view, now).unwrap_or(MarkOutcome::Consumed)
    }

    /// The user scrolled the viewport (the wheel): a scroll or reveal still
    /// pending settles now, as if it expired, so the mode never scrolls
    /// against the user. `Consumed` when none was pending.
    pub fn viewport_moved(&mut self, view: &MarkView<'_>) -> MarkOutcome {
        if self.flight.take().is_none() && self.revealing.take().is_none() {
            return MarkOutcome::Consumed;
        }
        self.give_up(view)
    }

    /// When a pending scroll or reveal expires, if one is pending: the app
    /// asks for a frame then.
    #[must_use]
    pub fn deadline(&self) -> Option<f64> {
        let flight = self.flight.map(|f| f.deadline);
        match (flight, self.revealing) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Clears a scroll `v` shows landed; gives up on a scroll or reveal
    /// past its deadline at `now`. `Some` (what giving up did) only when
    /// something expired.
    fn settle(&mut self, v: &MarkView<'_>, now: f64) -> Option<MarkOutcome> {
        let mut expired = false;
        if let Some(f) = self.flight {
            if f.settled(v) {
                self.flight = None;
            } else if now >= f.deadline {
                self.flight = None;
                expired = true;
            }
        }
        if self.revealing.is_some_and(|d| now >= d) {
            self.revealing = None;
            expired = true;
        }
        expired.then(|| self.give_up(v))
    }

    /// Gives up on what the viewport did not show: applies the queued
    /// moves in order, each move of rows going only as far as `v` shows
    /// (dropping the rest), or drops them all when the cursor is off screen;
    /// then a waiting copy goes ahead with the selection as it stands.
    fn give_up(&mut self, v: &MarkView<'_>) -> MarkOutcome {
        let rows = v.rows();
        while rows > 0
            && let Some((row, col)) = cell_of(self.cursor, v.row_starts, v.cols)
            && let Some(m) = self.queued.pop_front()
        {
            self.extend(m.extend);
            let (r, c) = match m.motion {
                Motion::Rows(n) => {
                    let target = (i64::from(row) + i64::from(n)).clamp(0, i64::from(rows - 1));
                    (u16::try_from(target).unwrap_or(row), col)
                }
                other => along_row(other, row, col, v),
            };
            self.set_cell(r, c, v);
        }
        self.queued.clear();
        if std::mem::take(&mut self.copy_queued) {
            return MarkOutcome::Copy(self.copy_selection());
        }
        MarkOutcome::Moved
    }

    /// Whether moves are waiting for the viewport.
    fn pending(&self) -> bool {
        !self.queued.is_empty()
    }

    /// Applies the queued moves in order as far as `v` allows, and asks for
    /// what the next needs: a reveal while the cursor is off screen, else
    /// the scroll to the row a move of rows owes (one at a time); then a
    /// queued copy. `Consumed` while it waits for the viewport.
    fn advance(&mut self, v: &MarkView<'_>, now: f64) -> MarkOutcome {
        if v.rows() == 0 || v.cols == 0 {
            return MarkOutcome::Consumed;
        }
        let Some((row, col)) = cell_of(self.cursor, v.row_starts, v.cols) else {
            if self.flight.is_some() || self.revealing.is_some() {
                return MarkOutcome::Consumed;
            }
            self.revealing = Some(now + SETTLE_SECS);
            return MarkOutcome::Reveal(self.cursor);
        };
        self.revealing = None;
        let (mut row, mut col) = (row, col);
        while let Some(m) = self.queued.front() {
            // The anchor is taken where the cursor is when its move starts.
            self.extend(m.extend);
            let (r, c) = match m.motion {
                Motion::Rows(n) => {
                    let (lo, hi) = row_bounds(row, v);
                    let n = n.clamp(lo, hi);
                    self.queued.set_front_rows(n);
                    let target = i64::from(row) + i64::from(n);
                    match u16::try_from(target) {
                        Ok(r) if r < v.rows() => (r, col),
                        _ => {
                            if self.flight.is_some() {
                                return MarkOutcome::Consumed;
                            }
                            let rows = scroll_needed(target, v);
                            self.flight = Some(Flight {
                                rows,
                                top: v.row_starts.first().copied(),
                                display_offset: v.display_offset,
                                deadline: now + SETTLE_SECS,
                            });
                            return MarkOutcome::Scroll(rows);
                        }
                    }
                }
                other => along_row(other, row, col, v),
            };
            self.queued.pop_front();
            self.set_cell(r, c, v);
            (row, col) = cell_of(self.cursor, v.row_starts, v.cols).unwrap_or((r, c));
        }
        if std::mem::take(&mut self.copy_queued) {
            return MarkOutcome::Copy(self.copy_selection());
        }
        MarkOutcome::Moved
    }

    /// Starts or extends the selection from the cursor for a move with
    /// Shift (`extend`); drops it for one without.
    fn extend(&mut self, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
    }

    /// Puts the cursor on viewport cell (`row`, `col`), off a wide
    /// character's spacer, never before the oldest text.
    fn set_cell(&mut self, row: u16, col: u16, v: &MarkView<'_>) {
        let col = step_off_spacer(v, row, col.min(v.cols.saturating_sub(1)), false);
        if let Some(start) = v.row_starts.get(usize::from(row)) {
            self.cursor = cell_pos(*start, col).max(v.oldest);
        }
    }
}

/// Where a move along the row (`Rows` excepted) from (`row`, `col`) lands.
fn along_row(m: Motion, row: u16, col: u16, v: &MarkView<'_>) -> (u16, u16) {
    let cols = v.cols;
    match m {
        Motion::Left => (row, step_off_spacer(v, row, col.saturating_sub(1), false)),
        Motion::Right => (row, step_off_spacer(v, row, (col + 1).min(cols - 1), true)),
        Motion::Home => (row, 0),
        Motion::End => (
            row,
            (0..cols)
                .rev()
                .find(|&c| v.cell(row, c).is_some_and(|x| !x.text.trim().is_empty()))
                .unwrap_or(0),
        ),
        Motion::WordLeft => word_left(v, row, col),
        Motion::WordRight => word_right(v, row, col),
        Motion::Rows(_) => (row, col),
    }
}

/// The move a key makes in a view of `rows` rows; `None` for any other key.
/// Ctrl makes Left and Right word moves; Alt is no move.
fn motion(key: Key, mods: Modifiers, rows: u16) -> Option<Motion> {
    if mods.alt || mods.mac_cmd {
        return None;
    }
    let page = i32::from(rows.max(1));
    Some(match key {
        Key::ArrowLeft if mods.ctrl => Motion::WordLeft,
        Key::ArrowRight if mods.ctrl => Motion::WordRight,
        Key::ArrowLeft => Motion::Left,
        Key::ArrowRight => Motion::Right,
        Key::ArrowUp => Motion::Rows(-1),
        Key::ArrowDown => Motion::Rows(1),
        Key::PageUp => Motion::Rows(-page),
        Key::PageDown => Motion::Rows(page),
        Key::Home => Motion::Home,
        Key::End => Motion::End,
        _ => return None,
    })
}

/// How far rows may be owed from viewport row `row`: up to the oldest row of
/// history, down to the live bottom. Scrolling does not change these bounds
/// (it moves the row and the room together).
fn row_bounds(row: u16, v: &MarkView<'_>) -> (i32, i32) {
    let up_room = i64::from(v.up_room());
    let down_room = i64::from(v.display_offset);
    let last = i64::from(v.rows().saturating_sub(1));
    let row = i64::from(row);
    let clamp = |x: i64| i32::try_from(x).unwrap_or(if x < 0 { i32::MIN } else { i32::MAX });
    (clamp(-(row + up_room)), clamp(last - row + down_room))
}

/// The scroll (positive: back into history) that brings viewport row
/// `target` on screen, within the history and down to the live bottom.
fn scroll_needed(target: i64, v: &MarkView<'_>) -> i32 {
    let last = i64::from(v.rows().saturating_sub(1));
    let rows = if target < 0 {
        (-target).min(i64::from(v.up_room()))
    } else if target > last {
        -(target - last).min(i64::from(v.display_offset))
    } else {
        0
    };
    i32::try_from(rows).unwrap_or(0)
}

/// `col`, or its neighbour when it is a wide character's spacer: the next
/// cell when moving `forward` (unless at the row's end), else the
/// character's first cell.
fn step_off_spacer(v: &MarkView<'_>, row: u16, col: u16, forward: bool) -> u16 {
    if !v.cell(row, col).is_some_and(|c| c.wide_spacer) {
        return col;
    }
    if forward && col + 1 < v.cols {
        col + 1
    } else {
        col.saturating_sub(1)
    }
}

/// Whether the viewport cell at flat index `i` (row-major) is part of a word;
/// a spacer takes its wide character's class.
fn word_at(v: &MarkView<'_>, i: usize) -> bool {
    let cell = |i: usize| v.cells.get(i);
    match cell(i) {
        Some(c) if c.wide_spacer && i > 0 => {
            cell(i - 1).is_some_and(|c| is_word_cell(c, v.word_chars))
        }
        Some(c) => is_word_cell(c, v.word_chars),
        None => false,
    }
}

/// Whether flat cells `i` and `i + 1` belong to one logical line: on the same
/// row, or across a row edge the line wraps over (the next row continues
/// the same line). A word never spans a hard line break, as the server's
/// word spans never do.
fn joined(v: &MarkView<'_>, i: usize) -> bool {
    let cols = usize::from(v.cols.max(1));
    if !(i + 1).is_multiple_of(cols) {
        return true;
    }
    let row = i / cols;
    match (v.row_starts.get(row), v.row_starts.get(row + 1)) {
        (Some(this), Some(next)) => this.screen == next.screen && this.line == next.line,
        _ => false,
    }
}

/// The viewport cell at flat index `i`.
fn cell_at(v: &MarkView<'_>, i: usize) -> (u16, u16) {
    let cols = usize::from(v.cols.max(1));
    (
        u16::try_from(i / cols).unwrap_or(u16::MAX),
        u16::try_from(i % cols).unwrap_or(0),
    )
}

/// The start of the next word after (`row`, `col`), going on across the
/// visible rows; the last cell when no word follows.
fn word_right(v: &MarkView<'_>, row: u16, col: u16) -> (u16, u16) {
    let n = usize::from(v.rows()) * usize::from(v.cols);
    let mut i = usize::from(row) * usize::from(v.cols) + usize::from(col);
    // The rest of the word under the cursor, up to its line's end.
    while i < n && word_at(v, i) {
        let goes_on = joined(v, i);
        i += 1;
        if !goes_on {
            break;
        }
    }
    while i < n && !word_at(v, i) {
        i += 1;
    }
    cell_at(v, i.min(n.saturating_sub(1)))
}

/// The start of the word before (`row`, `col`) (or of the word it is in),
/// going back across the visible rows; the first cell when none precedes.
fn word_left(v: &MarkView<'_>, row: u16, col: u16) -> (u16, u16) {
    let mut i = usize::from(row) * usize::from(v.cols) + usize::from(col);
    if i == 0 {
        return (0, 0);
    }
    i -= 1;
    while i > 0 && !word_at(v, i) {
        i -= 1;
    }
    while i > 0 && word_at(v, i - 1) && joined(v, i - 1) {
        i -= 1;
    }
    cell_at(v, i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_protocol::ScreenView;

    const COLS: u16 = 10;

    fn t() -> TerminalId {
        TerminalId::from(1)
    }

    fn p(line: u64, offset: u32) -> Pos {
        Pos::new(ScreenView::Primary, line, offset)
    }

    /// One unwrapped line per row, starting at `first`.
    fn starts(first: u64, rows: u64) -> Vec<Pos> {
        (first..first + rows).map(|l| p(l, 0)).collect()
    }

    /// The cells of rows holding `texts` (one char per cell, padded).
    fn cells(texts: &[&str]) -> Vec<DecodedCell> {
        let mut out = Vec::new();
        for text in texts {
            let mut row: Vec<DecodedCell> = text
                .chars()
                .map(|c| DecodedCell {
                    text: c.to_string(),
                    ..DecodedCell::default()
                })
                .collect();
            row.resize(usize::from(COLS), DecodedCell::default());
            out.extend(row);
        }
        out
    }

    struct Fixture {
        starts: Vec<Pos>,
        cells: Vec<DecodedCell>,
        display_offset: u32,
        history: u32,
        oldest: Pos,
        word_chars: String,
    }

    impl Fixture {
        /// `rows` blank unwrapped rows starting at line `first`, live.
        fn new(first: u64, rows: u64) -> Self {
            let blank: Vec<&str> = (0..rows).map(|_| "").collect();
            Self {
                starts: starts(first, rows),
                cells: cells(&blank),
                display_offset: 0,
                history: 0,
                oldest: p(0, 0),
                word_chars: jetty_config::DEFAULT_WORD_CHARS.to_owned(),
            }
        }

        fn view(&self) -> MarkView<'_> {
            MarkView {
                row_starts: &self.starts,
                cols: COLS,
                cells: &self.cells,
                display_offset: self.display_offset,
                history: self.history,
                oldest: self.oldest,
                word_chars: &self.word_chars,
            }
        }
    }

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn send(m: &mut MarkMode, f: &Fixture, key: Key, mods: Modifiers) -> MarkOutcome {
        send_at(m, f, key, mods, 0.0)
    }

    /// `send` at time `now`.
    fn send_at(m: &mut MarkMode, f: &Fixture, key: Key, mods: Modifiers, now: f64) -> MarkOutcome {
        let bindings = jetty_config::default_bindings();
        let input = MarkInput {
            bindings: &bindings,
            view: f.view(),
            now,
        };
        m.key(&press(key, mods), &input)
    }

    const NONE: Modifiers = Modifiers::NONE;
    const SHIFT: Modifiers = Modifiers::SHIFT;
    const CTRL: Modifiers = Modifiers::CTRL;

    fn ctrl_shift() -> Modifiers {
        Modifiers::CTRL | Modifiers::SHIFT
    }

    /// The mode takes the fixture's view as a new update.
    fn seen(m: &mut MarkMode, f: &Fixture) -> MarkOutcome {
        m.on_view(&f.view(), 0.0)
    }

    #[test]
    fn starts_at_the_terminal_cursor_or_the_last_row() {
        let rows = vec![p(7, 0), p(7, 10), p(8, 0)];
        assert_eq!(start_pos(&rows, COLS, Some((1, 3))), Some(p(7, 13)));
        // Hidden (None) or off screen: the last row's start.
        assert_eq!(start_pos(&rows, COLS, None), Some(p(8, 0)));
        assert_eq!(start_pos(&rows, COLS, Some((5, 0))), Some(p(8, 0)));
        assert_eq!(start_pos(&rows, COLS, Some((0, COLS))), Some(p(8, 0)));
        assert_eq!(start_pos(&[], COLS, Some((0, 0))), None);
    }

    #[test]
    fn arrows_move_and_shift_extends() {
        let f = Fixture::new(10, 5);
        let mut m = MarkMode::new(t(), p(12, 2));
        assert_eq!(send(&mut m, &f, Key::ArrowRight, NONE), MarkOutcome::Moved);
        assert_eq!((m.cursor, m.selection()), (p(12, 3), None));
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(11, 3));
        assert_eq!(send(&mut m, &f, Key::ArrowDown, NONE), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(12, 3));

        // Shift extends from where the cursor was.
        send(&mut m, &f, Key::ArrowLeft, SHIFT);
        send(&mut m, &f, Key::ArrowLeft, SHIFT);
        let sel = m.selection().expect("a selection");
        assert_eq!((sel.term, sel.anchor, sel.head), (t(), p(12, 3), p(12, 1)));
        assert_eq!(sel.kind, crate::selection::SelKind::Cell);
        send(&mut m, &f, Key::ArrowDown, SHIFT);
        let sel = m.selection().expect("a selection");
        assert_eq!((sel.anchor, sel.head), (p(12, 3), p(13, 1)));

        // Home and End go to the row's ends (End: its last text).
        send(&mut m, &f, Key::Home, SHIFT);
        assert_eq!(m.cursor, p(13, 0));
        let mut g = Fixture::new(10, 5);
        g.cells = cells(&["", "", "", "abc", ""]);
        send(&mut m, &g, Key::End, NONE);
        assert_eq!(m.cursor, p(13, 2));
        assert_eq!(m.selection(), None, "a move without Shift drops it");

        // Left and Right stop at the row's edges.
        send(&mut m, &f, Key::Home, NONE);
        send(&mut m, &f, Key::ArrowLeft, NONE);
        assert_eq!(m.cursor, p(13, 0));
        for _ in 0..COLS + 2 {
            send(&mut m, &f, Key::ArrowRight, NONE);
        }
        assert_eq!(m.cursor, p(13, u32::from(COLS) - 1));
    }

    #[test]
    fn moving_above_the_top_scrolls_and_clamps_at_the_oldest_line() {
        // Lines 10 to 14 on screen, 3 rows of history (lines 7 to 9) above.
        let mut f = Fixture::new(10, 5);
        f.history = 3;
        f.oldest = p(7, 0);
        let mut m = MarkMode::new(t(), p(11, 4));
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(10, 4));
        // Past the top: scroll (one scroll in flight at a time), and move
        // once the view has scrolled.
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Scroll(1));
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(10, 4), "the rows are owed until the view moves");
        // A view that has not scrolled yet moves nothing.
        assert_eq!(seen(&mut m, &f), MarkOutcome::Consumed);
        assert_eq!(m.cursor, p(10, 4));
        // The scroll landed: the row still needed is asked for from this view.
        f.display_offset = 1;
        f.starts = starts(9, 5);
        assert_eq!(seen(&mut m, &f), MarkOutcome::Scroll(1));
        f.display_offset = 2;
        f.starts = starts(8, 5);
        assert_eq!(seen(&mut m, &f), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(8, 4));
        // Owed rows are applied once.
        assert_eq!(seen(&mut m, &f), MarkOutcome::Consumed);

        // A page up asks only for the history left (1 row) and stops at the
        // oldest line.
        assert_eq!(send(&mut m, &f, Key::PageUp, NONE), MarkOutcome::Scroll(1));
        f.display_offset = 3;
        f.starts = starts(7, 5);
        assert_eq!(seen(&mut m, &f), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(7, 4));
        // At the top: no scroll, the cursor stays.
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(7, 4));
        assert_eq!(send(&mut m, &f, Key::PageUp, SHIFT), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(7, 4));
    }

    #[test]
    fn moving_below_the_live_bottom_stops() {
        let f = Fixture::new(10, 5);
        let mut m = MarkMode::new(t(), p(14, 1));
        assert_eq!(send(&mut m, &f, Key::ArrowDown, NONE), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(14, 1));
        let mut m = MarkMode::new(t(), p(11, 1));
        assert_eq!(send(&mut m, &f, Key::PageDown, NONE), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(14, 1), "a page down stops at the last row");

        // Scrolled back 2 rows: down past the bottom scrolls toward the live
        // screen, no further.
        let mut f = Fixture::new(8, 5);
        f.display_offset = 2;
        f.history = 5;
        let mut m = MarkMode::new(t(), p(12, 0));
        assert_eq!(
            send(&mut m, &f, Key::PageDown, NONE),
            MarkOutcome::Scroll(-2)
        );
        f.display_offset = 0;
        f.starts = starts(10, 5);
        assert_eq!(seen(&mut m, &f), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(14, 0));
    }

    #[test]
    fn owed_rows_follow_a_late_scroll_and_reach_the_oldest_row() {
        // History 3 above lines 10 to 14, live, the cursor on the top row.
        let mut f = Fixture::new(10, 5);
        f.history = 3;
        f.oldest = p(7, 0);
        let mut m = MarkMode::new(t(), p(10, 4));
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Scroll(1));
        // An update arrives without the scroll: wait, ask for nothing more.
        assert_eq!(seen(&mut m, &f), MarkOutcome::Consumed);
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(10, 4));
        // It lands: the second row is asked for from the view it shows.
        f.display_offset = 1;
        f.starts = starts(9, 5);
        assert_eq!(seen(&mut m, &f), MarkOutcome::Scroll(1));
        f.display_offset = 2;
        f.starts = starts(8, 5);
        assert_eq!(seen(&mut m, &f), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(8, 4));
        // The last row of history is still reachable.
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Scroll(1));
        f.display_offset = 3;
        f.starts = starts(7, 5);
        assert_eq!(seen(&mut m, &f), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(7, 4));
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(7, 4), "the oldest row");
        // Down moves down one row, with no scroll.
        assert_eq!(send(&mut m, &f, Key::ArrowDown, NONE), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(8, 4));
    }

    #[test]
    fn moves_pressed_during_a_scroll_apply_in_order() {
        // History 3 above lines 10 to 14, live, the cursor on the top row.
        let mut f = Fixture::new(10, 5);
        f.history = 3;
        f.oldest = p(7, 0);
        let mut m = MarkMode::new(t(), p(10, 4));
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Scroll(1));
        // Home then Left while the scroll is in flight.
        assert_eq!(send(&mut m, &f, Key::Home, NONE), MarkOutcome::Moved);
        assert_eq!(send(&mut m, &f, Key::ArrowLeft, NONE), MarkOutcome::Moved);
        f.display_offset = 1;
        f.starts = starts(9, 5);
        assert_eq!(seen(&mut m, &f), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(9, 0), "up, then Home, then Left");
        // Across kinds, Shift included: up, right, up (a second scroll),
        // then two Shift+Rights extending from where that leaves the cursor.
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Scroll(1));
        send(&mut m, &f, Key::ArrowRight, NONE);
        send(&mut m, &f, Key::ArrowUp, NONE);
        send(&mut m, &f, Key::ArrowRight, SHIFT);
        send(&mut m, &f, Key::ArrowRight, SHIFT);
        f.display_offset = 2;
        f.starts = starts(8, 5);
        assert_eq!(seen(&mut m, &f), MarkOutcome::Scroll(1));
        assert_eq!((m.cursor, m.selection()), (p(8, 1), None));
        f.display_offset = 3;
        f.starts = starts(7, 5);
        assert_eq!(seen(&mut m, &f), MarkOutcome::Moved);
        let sel = m.selection().expect("a selection");
        assert_eq!((sel.anchor, sel.head), (p(7, 1), p(7, 3)));
    }

    #[test]
    fn moves_past_the_bound_are_dropped_and_a_copy_waits_behind_the_rest() {
        let mut f = Fixture::new(10, 5);
        f.history = 3;
        f.oldest = p(7, 0);
        let mut m = MarkMode::new(t(), p(10, 0));
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Scroll(1));
        // The Up holds one place, the Rights all but one, a Shift+Up the
        // last; the newest past the bound are dropped.
        let rights = MAX_QUEUED_MOVES - 2;
        for _ in 0..rights {
            assert_eq!(send(&mut m, &f, Key::ArrowRight, SHIFT), MarkOutcome::Moved);
        }
        assert_eq!(send(&mut m, &f, Key::ArrowUp, SHIFT), MarkOutcome::Moved);
        for _ in 0..3 {
            assert_eq!(
                send(&mut m, &f, Key::ArrowRight, SHIFT),
                MarkOutcome::Consumed,
                "past the bound"
            );
        }
        // An Up after the dropped Rights would join the last Up: it is
        // dropped too, so what applies stays the first moves pressed.
        assert_eq!(
            send(&mut m, &f, Key::ArrowUp, SHIFT),
            MarkOutcome::Consumed,
            "after a dropped press"
        );
        assert_eq!(send(&mut m, &f, Key::Enter, NONE), MarkOutcome::Consumed);
        f.display_offset = 1;
        f.starts = starts(9, 5);
        // The Up and the Rights apply; the Shift+Up asks for its scroll.
        assert_eq!(seen(&mut m, &f), MarkOutcome::Scroll(1));
        f.display_offset = 2;
        f.starts = starts(8, 5);
        let want = Selection {
            term: t(),
            anchor: p(9, 0),
            head: p(8, u32::try_from(rights).unwrap()),
            kind: crate::selection::SelKind::Cell,
            word: None,
        };
        assert_eq!(seen(&mut m, &f), MarkOutcome::Copy(want), "one row up");
        // The queue emptied: presses are taken again.
        assert_eq!(send(&mut m, &f, Key::ArrowLeft, NONE), MarkOutcome::Moved);
    }

    #[test]
    fn output_before_the_scroll_lands_reveals_the_cursor() {
        let mut f = Fixture::new(10, 5);
        f.history = 10;
        let mut m = MarkMode::new(t(), p(10, 4));
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Scroll(1));
        // Three lines of output first: the cursor's text goes off the top.
        f.starts = starts(13, 5);
        f.history = 13;
        assert_eq!(seen(&mut m, &f), MarkOutcome::Consumed);
        // The scroll lands one row back: still off screen, so reveal it.
        f.display_offset = 1;
        f.starts = starts(12, 5);
        assert_eq!(seen(&mut m, &f), MarkOutcome::Reveal(p(10, 4)));
        assert_eq!(seen(&mut m, &f), MarkOutcome::Consumed, "one reveal");
        // The reveal put its row in the middle: the owed row is applied.
        f.display_offset = 5;
        f.starts = starts(8, 5);
        assert_eq!(seen(&mut m, &f), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(9, 4));
    }

    #[test]
    fn a_key_with_the_cursor_off_screen_reveals_it_first() {
        let mut f = Fixture::new(10, 5);
        f.history = 20;
        let mut m = MarkMode::new(t(), p(10, 4));
        // Output pushed the cursor's text off the top.
        f.starts = starts(15, 5);
        assert_eq!(
            send(&mut m, &f, Key::ArrowUp, SHIFT),
            MarkOutcome::Reveal(p(10, 4))
        );
        assert_eq!(m.cursor, p(10, 4), "the cursor stays on its text");
        assert_eq!(send(&mut m, &f, Key::ArrowUp, SHIFT), MarkOutcome::Moved);
        assert_eq!(send(&mut m, &f, Key::ArrowUp, SHIFT), MarkOutcome::Moved);
        // Enter waits for the moves.
        assert_eq!(send(&mut m, &f, Key::Enter, NONE), MarkOutcome::Consumed);
        // Revealed (its row is the 4th): three rows up, then the copy.
        f.display_offset = 8;
        f.starts = starts(7, 5);
        let want = Selection {
            term: t(),
            anchor: p(10, 4),
            head: p(7, 4),
            kind: crate::selection::SelKind::Cell,
            word: None,
        };
        assert_eq!(seen(&mut m, &f), MarkOutcome::Copy(want));
    }

    /// History 3 above lines 10 to 14, live, the cursor on the top row.
    fn top_row_with_history() -> (Fixture, MarkMode) {
        let mut f = Fixture::new(10, 5);
        f.history = 3;
        f.oldest = p(7, 0);
        (f, MarkMode::new(t(), p(10, 4)))
    }

    #[test]
    fn a_lost_scroll_expires_and_up_works_again() {
        let (f, mut m) = top_row_with_history();
        assert_eq!(
            send_at(&mut m, &f, Key::ArrowUp, NONE, 0.0),
            MarkOutcome::Scroll(1)
        );
        assert_eq!(m.tick(&f.view(), 0.1), MarkOutcome::Consumed);
        assert_eq!(
            send_at(&mut m, &f, Key::ArrowUp, NONE, 0.2),
            MarkOutcome::Moved
        );
        assert_eq!(m.deadline(), Some(SETTLE_SECS));
        // No view ever showed it: it expires, the rows are dropped.
        assert_eq!(m.tick(&f.view(), 0.3), MarkOutcome::Moved);
        assert_eq!((m.cursor, m.deadline()), (p(10, 4), None));
        assert_eq!(
            send_at(&mut m, &f, Key::ArrowUp, NONE, 0.4),
            MarkOutcome::Scroll(1)
        );
    }

    #[test]
    fn a_cancelled_reveal_expires_and_the_next_key_reveals_again() {
        let mut f = Fixture::new(10, 5);
        f.history = 20;
        let mut m = MarkMode::new(t(), p(10, 4));
        f.starts = starts(15, 5);
        let reveal = MarkOutcome::Reveal(p(10, 4));
        assert_eq!(send_at(&mut m, &f, Key::ArrowUp, NONE, 0.0), reveal);
        assert_eq!(
            send_at(&mut m, &f, Key::ArrowUp, NONE, 0.1),
            MarkOutcome::Moved
        );
        // The wheel undid it before any view showed the cursor: it expires.
        assert_eq!(m.tick(&f.view(), 0.3), MarkOutcome::Moved);
        assert_eq!(m.cursor, p(10, 4));
        assert_eq!(send_at(&mut m, &f, Key::ArrowUp, NONE, 0.4), reveal);
    }

    #[test]
    fn enter_during_a_lost_scroll_copies_at_expiry() {
        let (f, mut m) = top_row_with_history();
        assert_eq!(
            send_at(&mut m, &f, Key::ArrowUp, NONE, 0.0),
            MarkOutcome::Scroll(1)
        );
        // A wheel-down undid it: the update shows offset 0, history above.
        assert_eq!(m.on_view(&f.view(), 0.05), MarkOutcome::Consumed);
        assert_eq!(
            send_at(&mut m, &f, Key::ArrowUp, NONE, 0.1),
            MarkOutcome::Moved
        );
        // Enter waits for the moves; a later Down is not a move of its own.
        assert_eq!(
            send_at(&mut m, &f, Key::Enter, NONE, 0.15),
            MarkOutcome::Consumed
        );
        assert_eq!(
            send_at(&mut m, &f, Key::ArrowDown, NONE, 0.2),
            MarkOutcome::Consumed
        );
        assert_eq!(m.on_view(&f.view(), 0.22), MarkOutcome::Consumed);
        assert_eq!(m.cursor, p(10, 4));
        // At the deadline the copy goes ahead with the selection as it stands.
        assert_eq!(
            m.tick(&f.view(), 0.3),
            MarkOutcome::Copy(Selection::new(t(), p(10, 4)))
        );
        assert_eq!(m.deadline(), None);
    }

    #[test]
    fn a_wheel_scroll_settles_a_pending_scroll() {
        let (f, mut m) = top_row_with_history();
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Scroll(1));
        assert_eq!(m.viewport_moved(&f.view()), MarkOutcome::Moved);
        assert_eq!(m.deadline(), None);
        assert_eq!(
            m.viewport_moved(&f.view()),
            MarkOutcome::Consumed,
            "nothing pending"
        );
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Scroll(1));
    }

    #[test]
    fn words_stop_at_a_hard_line_break() {
        // A word in the last column, another at column 0 of the next row.
        let mut f = Fixture::new(10, 2);
        f.cells = cells(&["xy       z", "w rest"]);
        let mut m = MarkMode::new(t(), p(10, 0));
        send(&mut m, &f, Key::ArrowRight, CTRL);
        assert_eq!(m.cursor, p(10, 9), "to z");
        send(&mut m, &f, Key::ArrowRight, CTRL);
        assert_eq!(m.cursor, p(11, 0), "unwrapped: w is another word");
        send(&mut m, &f, Key::ArrowLeft, CTRL);
        assert_eq!(m.cursor, p(10, 9));
        // Wrapped (the second row continues line 10): zw is one word.
        f.starts = vec![p(10, 0), p(10, 10)];
        let mut m = MarkMode::new(t(), p(10, 0));
        send(&mut m, &f, Key::ArrowRight, CTRL);
        assert_eq!(m.cursor, p(10, 9), "to zw");
        send(&mut m, &f, Key::ArrowRight, CTRL);
        assert_eq!(m.cursor, p(10, 12), "to rest");
        send(&mut m, &f, Key::ArrowLeft, CTRL);
        assert_eq!(m.cursor, p(10, 9), "back to the start of zw");
    }

    #[test]
    fn word_moves_follow_word_chars() {
        let mut f = Fixture::new(10, 3);
        // `-`, `~`, `/`, `.` and `_` are word characters (the default set).
        f.cells = cells(&["ls -la ~/a", "", "b_c.d  e"]);
        let mut m = MarkMode::new(t(), p(10, 0));
        send(&mut m, &f, Key::ArrowRight, CTRL);
        assert_eq!(m.cursor, p(10, 3), "to -la");
        send(&mut m, &f, Key::ArrowRight, CTRL);
        assert_eq!(m.cursor, p(10, 7), "to ~/a");
        // At the row's edge the move goes on to the next visible row with a word.
        send(&mut m, &f, Key::ArrowRight, CTRL);
        assert_eq!(m.cursor, p(12, 0), "to b_c.d, past the blank row");
        send(&mut m, &f, Key::ArrowRight, CTRL);
        assert_eq!(m.cursor, p(12, 7), "to e");
        // Back again.
        send(&mut m, &f, Key::ArrowLeft, CTRL);
        assert_eq!(m.cursor, p(12, 0));
        send(&mut m, &f, Key::ArrowLeft, CTRL);
        assert_eq!(m.cursor, p(10, 7));
        send(&mut m, &f, Key::ArrowLeft, ctrl_shift());
        assert_eq!(m.cursor, p(10, 3));
        let sel = m.selection().expect("Ctrl+Shift extends by word");
        assert_eq!((sel.anchor, sel.head), (p(10, 7), p(10, 3)));
        send(&mut m, &f, Key::ArrowLeft, CTRL);
        assert_eq!(m.cursor, p(10, 0));
        send(&mut m, &f, Key::ArrowLeft, CTRL);
        assert_eq!(m.cursor, p(10, 0), "stops at the first cell");
    }

    #[test]
    fn word_moves_use_the_configured_word_chars() {
        let mut f = Fixture::new(10, 1);
        f.cells = cells(&["x=1 a?b"]);
        // The default joins `=` and `?`.
        let mut m = MarkMode::new(t(), p(10, 0));
        send(&mut m, &f, Key::ArrowRight, CTRL);
        assert_eq!(m.cursor, p(10, 4), "x=1 is one word");
        // With no word characters, `=` breaks the word.
        f.word_chars = String::new();
        let mut m = MarkMode::new(t(), p(10, 0));
        send(&mut m, &f, Key::ArrowRight, CTRL);
        assert_eq!(m.cursor, p(10, 2), "x, then 1");
    }

    #[test]
    fn enter_copies_and_exits() {
        let f = Fixture::new(10, 5);
        let mut m = MarkMode::new(t(), p(12, 4));
        // No selection: the cursor's cell.
        assert_eq!(
            send(&mut m, &f, Key::Enter, NONE),
            MarkOutcome::Copy(Selection::new(t(), p(12, 4)))
        );
        send(&mut m, &f, Key::ArrowRight, SHIFT);
        let want = Selection {
            term: t(),
            anchor: p(12, 4),
            head: p(12, 5),
            kind: crate::selection::SelKind::Cell,
            word: None,
        };
        assert_eq!(
            send(&mut m, &f, Key::Enter, NONE),
            MarkOutcome::Copy(want.clone())
        );
        // The copy chord copies too.
        assert_eq!(
            send(&mut m, &f, Key::C, ctrl_shift()),
            MarkOutcome::Copy(want)
        );
        // Esc and the select mode chord leave.
        assert_eq!(send(&mut m, &f, Key::Escape, NONE), MarkOutcome::Exit);
        assert_eq!(send(&mut m, &f, Key::M, ctrl_shift()), MarkOutcome::Exit);
    }

    #[test]
    fn cursor_stays_on_its_text_while_output_streams() {
        let mut f = Fixture::new(10, 5);
        f.history = 10;
        let mut m = MarkMode::new(t(), p(13, 2));
        assert_eq!(cell_of(m.cursor, &f.starts, COLS), Some((3, 2)));
        // Three lines of output: the rows start three lines later.
        f.starts = starts(13, 5);
        assert_eq!(seen(&mut m, &f), MarkOutcome::Consumed);
        assert_eq!(m.cursor, p(13, 2), "the cursor's position is unchanged");
        assert_eq!(cell_of(m.cursor, &f.starts, COLS), Some((0, 2)));
        // Up from there is the row above its text, which needs a scroll.
        assert_eq!(send(&mut m, &f, Key::ArrowUp, NONE), MarkOutcome::Scroll(1));
        // Off screen entirely: nothing to draw.
        f.starts = starts(20, 5);
        assert_eq!(cell_of(m.cursor, &f.starts, COLS), None);
        assert!(m.text_gone(&MarkView {
            oldest: p(14, 0),
            ..f.view()
        }));
        let alt: Vec<Pos> = (0..5)
            .map(|l| Pos::new(ScreenView::Alternate, l, 0))
            .collect();
        assert!(m.text_gone(&MarkView {
            row_starts: &alt,
            ..f.view()
        }));
        assert!(!m.text_gone(&f.view()));
    }

    #[test]
    fn every_key_is_consumed() {
        let f = Fixture::new(10, 5);
        let mut m = MarkMode::new(t(), p(12, 4));
        let before = m.clone();
        let release = Event::Key {
            key: Key::ArrowUp,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: NONE,
        };
        let events = [
            Event::Text("a".into()),
            Event::Paste("pasted".into()),
            press(Key::A, NONE),
            press(Key::C, CTRL),
            press(Key::Tab, NONE),
            press(Key::F12, NONE),
            press(Key::T, ctrl_shift()),
            press(Key::ArrowLeft, Modifiers::ALT),
            press(Key::Backspace, NONE),
            release,
            Event::Ime(egui::ImeEvent::Commit("字".into())),
        ];
        let bindings = jetty_config::default_bindings();
        let input = MarkInput {
            bindings: &bindings,
            view: f.view(),
            now: 0.0,
        };
        for ev in &events {
            assert_eq!(m.key(ev, &input), MarkOutcome::Consumed, "{ev:?}");
        }
        assert_eq!(m, before, "nothing moved");
    }
}
