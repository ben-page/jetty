//! `Terminal`: the embedder's facade over the parser, the state and the queries.

use std::time::Instant;

use crate::config::{Config, Size};
use crate::dispatch::{Dispatcher, Hooked};
use crate::event::Sink;
use crate::grid::{DamageReport, Grid, Point, Position, Row, ScreenKind, Styles};
use crate::input::{self, KeyEvent, MouseEvent};
use crate::ops::{self, Ctx};
use crate::parser::Parser;
use crate::query::{
    self, Direction, LinkAt, QueryError, RangeStep, Search, SearchStep, SpanKind, TextProgress,
    TextRange, TextShape,
};
use crate::state::{CursorShape, DecMode, KittyFlags, Modes, State};

/// Where the cursor is and how it is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CursorState {
    /// The row, 0 at the top of the screen.
    pub row: u16,
    /// The column, 0 at the left.
    pub col: u16,
    /// The last column was written and the next character wraps first.
    pub pending_wrap: bool,
    /// Whether the cursor is shown (DECTCEM).
    pub visible: bool,
    /// The shape a program asked for.
    pub shape: CursorShape,
    /// Whether the program asked for a blinking cursor.
    pub blink: bool,
}

/// What the host last saw of the parts of the state that are not rows, to tell what changed.
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    cursor: CursorState,
    modes: Modes,
    kitty: KittyFlags,
}

impl Seen {
    fn of(state: &State) -> Self {
        Self {
            cursor: cursor_state(state),
            modes: state.modes,
            kitty: kitty_flags(state),
        }
    }
}

/// A terminal: feed it the program's output bytes and read the screen back.
///
/// It owns the parser and all state, never blocks, and does no I/O; replies and events go to the [`Sink`] given to
/// [`Terminal::feed`].
#[derive(Debug)]
pub struct Terminal {
    parser: Parser,
    hooked: Hooked,
    state: State,
    seen: Seen,
}

impl Terminal {
    /// A blank terminal configured by `config`.
    #[must_use]
    pub fn new(config: Config) -> Self {
        let state = State::new(config);
        Self {
            parser: Parser::new(),
            hooked: Hooked::None,
            seen: Seen::of(&state),
            state,
        }
    }

    /// Consumes `bytes` of program output. Replies and events go to `sink` in the order of the bytes that caused
    /// them; `now` is the time of this call. A synchronized update whose deadline is at or before `now` ends first.
    pub fn feed<S: Sink>(&mut self, bytes: &[u8], now: Instant, sink: &mut S) {
        self.state.sync.settle(now);
        let mut dispatcher = Dispatcher {
            ctx: Ctx {
                state: &mut self.state,
                sink,
                now,
            },
            hooked: &mut self.hooked,
        };
        self.parser.advance(bytes, &mut dispatcher);
    }

    /// Gives the terminal a new size. The primary screen reflows its text; the alternate screen truncates.
    pub fn resize(&mut self, size: Size) {
        ops::resize::resize(&mut self.state, size);
    }

    /// The size of the screen.
    #[must_use]
    pub fn size(&self) -> Size {
        self.grid().size()
    }

    /// The active screen's grid.
    #[must_use]
    pub fn grid(&self) -> &Grid {
        &self.state.screens.active().grid
    }

    /// Which screen is active.
    #[must_use]
    pub fn screen_kind(&self) -> ScreenKind {
        self.state.screens.kind()
    }

    /// The styles the grid's cells refer to.
    #[must_use]
    pub fn styles(&self) -> &Styles {
        &self.state.styles
    }

    /// The mode flags.
    #[must_use]
    pub fn modes(&self) -> &Modes {
        &self.state.modes
    }

    /// The kitty keyboard flags of the active screen; empty when the feature is off.
    #[must_use]
    pub fn kitty_flags(&self) -> KittyFlags {
        kitty_flags(&self.state)
    }

    /// The cursor of the active screen.
    #[must_use]
    pub fn cursor(&self) -> CursorState {
        cursor_state(&self.state)
    }

    /// Replaces `rows` with the screen rows that changed since the last call, ascending, and says whether that is
    /// every row and whether the cursor or a mode changed. `now` is the time of this call.
    ///
    /// Nothing is reported while a synchronized update holds the display. A hold whose deadline is at or before
    /// `now` ends here, and a hold that ended that way owes one report, made even if a new update has begun since.
    #[must_use]
    pub fn take_damage(&mut self, now: Instant, rows: &mut Vec<u16>) -> DamageReport {
        rows.clear();
        self.state.sync.settle(now);
        if self.state.sync.holds() {
            return DamageReport::default();
        }
        self.state.sync.presented();
        let seen = Seen::of(&self.state);
        let cursor_or_modes = seen != self.seen;
        self.seen = seen;
        let grid = &mut self.state.screens.active_mut().grid;
        let full = self.state.viewport.take_damage(grid, rows);
        DamageReport {
            full,
            cursor_or_modes,
        }
    }

    /// When the current synchronized update ends by itself, if one is held: its latest begin's deadline, never
    /// later than the cap on the total hold. A deadline at or before the caller's time is no longer a hold; the
    /// next [`feed`](Self::feed) or [`take_damage`](Self::take_damage) ends it.
    #[must_use]
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.state.sync.deadline()
    }

    /// How many times a synchronized update was released before its end; a reader that saw another value has a
    /// frame to show.
    #[must_use]
    pub fn sync_releases(&self) -> u64 {
        self.state.sync.releases()
    }

    /// Ends a synchronized update now; mode `?2026` stays set, as it does when the deadline ends one.
    pub fn flush_sync(&mut self) {
        self.state.sync.flush();
    }

    /// Scrolls the viewport by `delta` rows; positive goes into history.
    pub fn scroll_viewport(&mut self, delta: i64) {
        let grid = &self.state.screens.active().grid;
        self.state.viewport.scroll(grid, delta);
    }

    /// Returns the viewport to the live screen.
    pub fn scroll_viewport_to_bottom(&mut self) {
        self.state.viewport.scroll_to_bottom();
    }

    /// How many rows into history the viewport is.
    #[must_use]
    pub fn viewport_offset(&self) -> usize {
        self.state.viewport.offset(self.grid())
    }

    /// The row shown at screen row `row` of the viewport.
    #[must_use]
    pub fn viewport_row(&self, row: u16) -> Option<&Row> {
        self.state.viewport.row(self.grid(), row)
    }

    /// The position naming `point`, which stays valid while the text scrolls.
    #[must_use]
    pub fn position_at(&self, point: Point) -> Option<Position> {
        self.state.screens.position_at(point)
    }

    /// Where `position` is now; `None` when its text is gone.
    #[must_use]
    pub fn locate(&self, position: Position) -> Option<Point> {
        self.state.screens.locate(position)
    }

    /// Appends the bytes `event` sends to the program.
    pub fn encode_key(&self, event: &KeyEvent, out: &mut Vec<u8>) {
        input::encode_key(&self.state.modes, self.kitty_flags(), event, out);
    }

    /// Appends the bytes pasting `text` sends, bracketed when the program asked.
    pub fn encode_paste(&self, text: &str, out: &mut Vec<u8>) {
        input::encode_paste(&self.state.modes, text, out);
    }

    /// Appends the bytes a focus change sends, when the program asked to hear of it.
    pub fn encode_focus(&self, focused: bool, out: &mut Vec<u8>) {
        input::encode_focus(&self.state.modes, focused, out);
    }

    /// Appends the bytes a mouse event sends, when the program asked to hear of it.
    pub fn encode_mouse(&self, event: &MouseEvent, out: &mut Vec<u8>) {
        input::encode_mouse(&self.state.modes, self.screen_kind(), event, out);
    }

    /// Appends the bytes committing `text` with no key sends (an IME commit).
    pub fn encode_text(&self, text: &str, out: &mut Vec<u8>) {
        input::encode_text(self.kitty_flags(), text, out);
    }

    /// Appends the text from `from` to `to` to `out`, visiting at most `budget` rows.
    ///
    /// # Errors
    ///
    /// [`QueryError`] when a position is stale or on the other screen.
    pub fn text(
        &self,
        from: Position,
        to: Position,
        shape: TextShape,
        budget: usize,
        out: &mut String,
    ) -> Result<TextProgress, QueryError> {
        query::text(&self.state.screens, from, to, shape, budget, out)
    }

    /// Looks for `search` from `from` in `direction`, visiting at most `budget` rows.
    ///
    /// # Errors
    ///
    /// [`QueryError`] when `from` is stale or on the other screen.
    pub fn search(
        &self,
        search: &Search,
        from: Position,
        direction: Direction,
        budget: usize,
    ) -> Result<SearchStep, QueryError> {
        query::search(&self.state.screens, search, from, direction, budget)
    }

    /// Appends to `out` every match of `search` that starts from `from` to `to`, both included, in text order,
    /// visiting at most `budget` rows, and stops once `out` holds `cap` matches. Each logical line is tiled once, so
    /// a line with many matches costs one pass, not one per match.
    ///
    /// # Errors
    ///
    /// [`QueryError`] when a position is stale or on the other screen.
    pub fn search_range(
        &self,
        search: &Search,
        from: Position,
        to: Position,
        cap: usize,
        budget: usize,
        out: &mut Vec<TextRange>,
    ) -> Result<RangeStep, QueryError> {
        query::search_range(&self.state.screens, search, from, to, cap, budget, out)
    }

    /// The word or line around `at`; `word_chars` are the punctuation characters that belong to words.
    ///
    /// # Errors
    ///
    /// [`QueryError`] when `at` is stale or on the other screen.
    pub fn span(
        &self,
        at: Position,
        kind: SpanKind,
        word_chars: &str,
    ) -> Result<TextRange, QueryError> {
        query::span(&self.state.screens, at, kind, word_chars)
    }

    /// The nearest prompt from `from` in `direction`.
    ///
    /// No product code calls this yet, only `tools/vt-diff`; prompt navigation (#62) will.
    ///
    /// # Errors
    ///
    /// [`QueryError`] when `from` is stale or on the other screen.
    pub fn prompt(
        &self,
        from: Position,
        direction: Direction,
    ) -> Result<Option<Position>, QueryError> {
        query::prompt(&self.state.screens, from, direction)
    }

    /// The OSC 8 link at `at`, if any: its URI and the ranges it covers.
    ///
    /// The ranges are the contiguous run of cells carrying the link through soft wraps and, when the program gave
    /// the link an `id`, every other run of the same id and URI in the viewport.
    ///
    /// # Errors
    ///
    /// [`QueryError`] when `at` is stale or on the other screen.
    pub fn link_at(&self, at: Position) -> Result<Option<LinkAt<'_>>, QueryError> {
        query::link_at(&self.state, at)
    }

    /// The output of the command that holds `at`.
    ///
    /// No product code calls this yet, only `tools/vt-diff`; selecting and copying a command's output (#62) and
    /// command blocks (#115) will.
    ///
    /// # Errors
    ///
    /// [`QueryError`] when `at` is stale or on the other screen.
    pub fn command_output(&self, at: Position) -> Result<Option<TextRange>, QueryError> {
        query::command_output(&self.state.screens, at)
    }
}

fn kitty_flags(state: &State) -> KittyFlags {
    if state.config.features.kitty_keyboard {
        state.screens.active().kitty.current()
    } else {
        KittyFlags::empty()
    }
}

fn cursor_state(state: &State) -> CursorState {
    let cursor = state.screens.active().cursor;
    CursorState {
        row: cursor.row(),
        col: cursor.col(),
        pending_wrap: cursor.pending_wrap(),
        visible: state.modes.dec(DecMode::ShowCursor),
        shape: state.cursor_style.shape,
        blink: state.cursor_style.blink,
    }
}

#[cfg(test)]
mod random;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Links;

    fn uri_at(t: &Terminal, col: u16) -> Option<String> {
        let at = t.position_at(Point { row: 0, col })?;
        let link = t.link_at(at).ok()??;
        Some(link.uri.to_owned())
    }

    #[test]
    fn the_link_table_stops_at_its_ceiling() {
        // A small ceiling stands for the real 64 MiB: each link below costs about 1 KiB, so 16 fit.
        const CEILING: usize = 16 << 10;
        let mut t = Terminal::new(Config::new(Size::new(100, 1)));
        t.state.links = Links::with_ceiling(CEILING);
        let pad = "p".repeat(1_000);
        let mut bytes = Vec::new();
        for n in 0..40 {
            bytes.extend_from_slice(format!("\x1b]8;;{pad}{n:02}\x1b\\x").as_bytes());
        }
        t.feed(&bytes, Instant::now(), &mut Vec::new());
        let linked = (0..40).filter(|&col| uri_at(&t, col).is_some()).count();
        assert!(
            (1..40).contains(&linked),
            "{linked} cells linked: the ceiling refused none or all"
        );
        assert_eq!(
            uri_at(&t, 39),
            None,
            "past the ceiling an OSC 8 starts no link and the text prints unlinked"
        );
        let held = t.state.links.len();
        t.feed(
            format!("\x1b]8;;{pad}new\x1b\\y").as_bytes(),
            Instant::now(),
            &mut Vec::new(),
        );
        assert_eq!(t.state.links.len(), held, "the table stopped growing");

        t.feed(b"\x1b[2J\x1b[H", Instant::now(), &mut Vec::new());
        ops::sgr::collect(&mut t.state);
        t.feed(b"\x1b]8;;again\x1b\\z", Instant::now(), &mut Vec::new());
        assert_eq!(
            uri_at(&t, 0).as_deref(),
            Some("again"),
            "once the rows are cleared and collected, links work again"
        );
    }
}
