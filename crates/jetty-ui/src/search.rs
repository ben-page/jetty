//! The search bar's model (pure, tested): the query, the regex toggle, the
//! current match and the visible matches, and the requests they send.
//!
//! The server searches (`ClientMsg::Search`, one match at a time, and
//! `ClientMsg::SearchVisible`, every match in the viewport); the bar only
//! decides what to ask for and keeps the answers. Typing searches toward
//! older text from the viewport's last cell; Enter moves to the next older
//! match and Shift+Enter to the next newer one, from the current match. A
//! search that finds nothing wraps once from the edge of the text. Every
//! key, `Text` and `Paste` event goes to the bar while it is open: none
//! reaches a terminal.

use egui::{Event, Key, Modifiers};
use jetty_config::{Action, Chord};
use jetty_protocol::{
    ClientMsg, Direction, MAX_SEARCH_PATTERN, PatternKind, Pos, PosRange, SearchOutcome,
    SearchQuery, TerminalId,
};

/// Where searches start and wrap, from the terminal's view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchEdges {
    /// Where typing starts: the viewport's last row, at its last cell.
    pub start: Pos,
    /// The newest text the client has seen: the last row of the latest live
    /// update, at its last cell. A backward search wraps from here.
    pub newest: Pos,
    /// The oldest position the terminal still holds. A forward search wraps
    /// from here.
    pub oldest: Pos,
}

impl SearchEdges {
    /// The edges of a view whose rows start at `row_starts`; `live_bottom`
    /// is the last row start of the latest live update (see
    /// [`crate::term_view::TermView::live_bottom`]), used only when it is on
    /// the viewport's screen. `None` for a view with no rows.
    #[must_use]
    pub fn of(row_starts: &[Pos], live_bottom: Option<Pos>, oldest: Pos) -> Option<Self> {
        let last = row_starts.last()?;
        let start = Pos::new(last.screen, last.line, u32::MAX);
        let newest = live_bottom
            .filter(|b| b.screen == last.screen)
            .map_or(start, |b| Pos::new(b.screen, b.line, u32::MAX));
        Some(Self {
            start,
            newest,
            oldest,
        })
    }
}

/// What the bar says about the last search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchStatus {
    /// Nothing to say: the query is empty, or the current match is gone.
    Idle,
    /// A search is on its way.
    Searching,
    /// The current match was found; `wrapped` when the search went past the
    /// edge of the text and started again from the other end.
    Found {
        /// The search wrapped.
        wrapped: bool,
    },
    /// Nothing matches.
    NotFound,
    /// The pattern is not a valid regular expression.
    BadQuery,
}

impl SearchStatus {
    /// The words the bar shows for this status; empty when it shows none.
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::Found { wrapped: true } => "Wrapped",
            Self::NotFound => "No matches",
            Self::BadQuery => "Invalid pattern",
            Self::Idle | Self::Searching | Self::Found { wrapped: false } => "",
        }
    }
}

/// What a key, `Text` or `Paste` event did in the bar.
#[derive(Clone, Debug, PartialEq)]
pub enum BarKey {
    /// The bar took it; nothing to send.
    Consumed,
    /// Send this search to the server.
    Send(ClientMsg),
    /// Ask for the clipboard: its text arrives as a `Paste` event and goes
    /// into the query.
    Paste,
    /// Close the bar.
    Close,
    /// Copy the window's selection (the copy chord); the bar stays open.
    Copy,
}

/// What the bar needs to read a key: the shortcuts (to know the paste
/// chord) and where searches start.
pub struct BarInput<'a> {
    /// The configured shortcuts.
    pub bindings: &'a [(Chord, Action)],
    /// Where searches start and wrap.
    pub edges: SearchEdges,
}

/// The search last sent, waiting for its answer.
#[derive(Clone, Copy, Debug)]
struct PendingSearch {
    id: u32,
    direction: Direction,
    from: Pos,
    /// This is the once-only search from the edge.
    wrapped: bool,
}

/// What a visible-matches request covered: the viewport and the query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct VisibleKey {
    first: Pos,
    last: Pos,
    cols: u16,
    generation: u32,
}

/// The visible-matches request waiting for its answer.
#[derive(Clone, Copy, Debug)]
struct VisibleInFlight {
    id: u32,
    /// The query's generation when it was sent.
    generation: u32,
}

/// The search bar of one terminal.
#[derive(Debug)]
pub struct SearchBar {
    /// The terminal searched.
    pub term: TerminalId,
    /// The pattern typed so far (at most `MAX_SEARCH_PATTERN` bytes).
    pub query: String,
    /// The pattern is a regular expression (Alt+R).
    pub regex: bool,
    /// What the last search found.
    pub status: SearchStatus,
    /// The match the bar moved to.
    pub current: Option<PosRange>,
    /// Every match starting in the viewport, as last answered (reused: cleared,
    /// never dropped).
    pub visible: Vec<PosRange>,
    next_id: u32,
    search: Option<PendingSearch>,
    /// What the last visible-matches request covered; `None` once rows
    /// changed under it.
    visible_sent: Option<VisibleKey>,
    visible_in_flight: Option<VisibleInFlight>,
    /// Bumped whenever the query or the regex flag changes.
    generation: u32,
    /// Drop the next `Text`: it belongs to a chord the bar used.
    suppress_text: bool,
}

/// The window's search bar, while open, and the request ids, which outlive
/// each bar: a reopened bar never takes an answer meant for the one before.
#[derive(Debug, Default)]
pub struct SearchSlot {
    bar: Option<SearchBar>,
    /// The last request id a closed bar used.
    last_id: u32,
}

impl SearchSlot {
    /// The open bar.
    #[must_use]
    pub fn bar(&self) -> Option<&SearchBar> {
        self.bar.as_ref()
    }

    /// The open bar, to change.
    pub fn bar_mut(&mut self) -> Option<&mut SearchBar> {
        self.bar.as_mut()
    }

    /// Opens a bar on `term`. An open bar on `term` stays as it is (its
    /// query too); one on another terminal closes first.
    pub fn open(&mut self, term: TerminalId) {
        if self.bar.as_ref().is_some_and(|b| b.term == term) {
            return;
        }
        self.close();
        let mut bar = SearchBar::new(term);
        bar.next_id = self.last_id;
        self.bar = Some(bar);
    }

    /// Closes the bar, keeping its last request id.
    pub fn close(&mut self) {
        if let Some(bar) = self.bar.take() {
            self.last_id = bar.next_id;
        }
    }
}

impl SearchBar {
    /// An empty bar for `term`. The `Text` of the chord that opened it, if
    /// one follows in the same frame, is dropped.
    #[must_use]
    pub fn new(term: TerminalId) -> Self {
        Self {
            term,
            query: String::new(),
            regex: false,
            status: SearchStatus::Idle,
            current: None,
            visible: Vec::new(),
            next_id: 0,
            search: None,
            visible_sent: None,
            visible_in_flight: None,
            generation: 0,
            suppress_text: true,
        }
    }

    /// Reads one input event. Text and pasted text append to the query and
    /// search toward older text from the viewport's last cell; Backspace
    /// deletes; Enter searches toward older text from the current match,
    /// Shift+Enter toward newer; Alt+R toggles regex and searches again;
    /// the paste chord asks for the clipboard; the copy chord copies the
    /// window's selection; Esc or the find chord closes. Every other event
    /// is consumed. Text that would take the query past
    /// `MAX_SEARCH_PATTERN` bytes is not added.
    pub fn key(&mut self, ev: &Event, input: &BarInput<'_>) -> BarKey {
        match ev {
            Event::Text(text) => {
                if std::mem::take(&mut self.suppress_text) {
                    BarKey::Consumed
                } else {
                    self.append(text, &input.edges)
                }
            }
            Event::Paste(text) => self.append(text, &input.edges),
            Event::Key {
                key,
                physical_key,
                pressed: true,
                modifiers,
                ..
            } => self.press(*key, *physical_key, *modifiers, input),
            _ => BarKey::Consumed,
        }
    }

    /// A key press: the bar's own keys, the paste, copy or find chord, or
    /// nothing.
    fn press(
        &mut self,
        key: Key,
        physical: Option<Key>,
        mods: Modifiers,
        input: &BarInput<'_>,
    ) -> BarKey {
        if is_paste(key, physical, mods, input.bindings) {
            self.suppress_text = true;
            return BarKey::Paste;
        }
        match crate::shortcuts::match_action(input.bindings, key, physical, mods) {
            Some(Action::Copy) => {
                self.suppress_text = true;
                return BarKey::Copy;
            }
            Some(Action::Find) => return BarKey::Close,
            _ => {}
        }
        let chord = mods.ctrl || mods.alt || mods.mac_cmd;
        match key {
            Key::Escape if !chord => BarKey::Close,
            Key::Enter if !chord => {
                let direction = if mods.shift {
                    Direction::Forward
                } else {
                    Direction::Backward
                };
                self.step(direction, &input.edges)
            }
            Key::Backspace if !chord => {
                if self.query.pop().is_some() {
                    self.query_changed(&input.edges)
                } else {
                    BarKey::Consumed
                }
            }
            Key::R if mods.alt && !mods.ctrl && !mods.shift => {
                self.suppress_text = true;
                self.regex = !self.regex;
                self.query_changed(&input.edges)
            }
            _ => {
                // A chord types nothing, even where the platform sends text.
                self.suppress_text = chord;
                BarKey::Consumed
            }
        }
    }

    /// Appends `text` without its control characters, stopping before the
    /// first character that would not fit whole.
    fn append(&mut self, text: &str, edges: &SearchEdges) -> BarKey {
        let before = self.query.len();
        for c in text.chars().filter(|c| !c.is_control()) {
            if self.query.len() + c.len_utf8() > MAX_SEARCH_PATTERN {
                break;
            }
            self.query.push(c);
        }
        if self.query.len() == before {
            BarKey::Consumed
        } else {
            self.query_changed(edges)
        }
    }

    /// The query or the regex flag changed: earlier matches no longer
    /// apply, and a non-empty query searches from the viewport's last cell.
    fn query_changed(&mut self, edges: &SearchEdges) -> BarKey {
        self.generation = self.generation.wrapping_add(1);
        self.current = None;
        self.visible.clear();
        if self.query.is_empty() {
            self.search = None;
            self.status = SearchStatus::Idle;
            return BarKey::Consumed;
        }
        BarKey::Send(self.send_search(Direction::Backward, edges.start, false))
    }

    /// Enter or Shift+Enter: the next match from the current one (from the
    /// viewport's last cell when there is none).
    fn step(&mut self, direction: Direction, edges: &SearchEdges) -> BarKey {
        if self.query.is_empty() || self.status == SearchStatus::BadQuery {
            return BarKey::Consumed;
        }
        let from = self.current.map_or(edges.start, |c| c.start);
        BarKey::Send(self.send_search(direction, from, false))
    }

    /// The search for the query from `from`, remembered as the one whose
    /// answer is wanted.
    fn send_search(&mut self, direction: Direction, from: Pos, wrapped: bool) -> ClientMsg {
        let id = self.next_request();
        self.search = Some(PendingSearch {
            id,
            direction,
            from,
            wrapped,
        });
        self.status = SearchStatus::Searching;
        ClientMsg::Search {
            term: self.term,
            request: id,
            query: self.query_from(from, direction),
        }
    }

    /// The query as the server takes it: smart case, literal or regex.
    fn query_from(&self, from: Pos, direction: Direction) -> SearchQuery {
        let mut q = SearchQuery::new(self.query.clone(), from);
        q.kind = if self.regex {
            PatternKind::Regex
        } else {
            PatternKind::Literal
        };
        q.direction = direction;
        q
    }

    fn next_request(&mut self) -> u32 {
        self.next_id = self.next_id.wrapping_add(1);
        self.next_id
    }

    /// Takes the answer to a search: a found match becomes current and is
    /// revealed (`ScrollTo`); nothing found wraps once from the edge (the
    /// search returned). Answers to any but the latest search are ignored.
    pub fn on_result(
        &mut self,
        id: u32,
        outcome: SearchOutcome,
        edges: &SearchEdges,
    ) -> Option<ClientMsg> {
        let p = self.search.filter(|p| p.id == id)?;
        self.search = None;
        match outcome {
            SearchOutcome::Found(range) => {
                self.current = Some(range);
                self.status = SearchStatus::Found { wrapped: p.wrapped };
                Some(ClientMsg::ScrollTo {
                    term: self.term,
                    at: range.start,
                })
            }
            SearchOutcome::BadPattern(_) => {
                self.current = None;
                self.visible.clear();
                self.status = SearchStatus::BadQuery;
                None
            }
            outcome => {
                if outcome == SearchOutcome::Gone {
                    self.current = None;
                }
                let edge = match p.direction {
                    Direction::Forward => edges.oldest,
                    _ => edges.newest,
                };
                // Once, and only if the search did not already start at the edge
                // (a current match always lies inside it).
                if !p.wrapped && (self.current.is_some() || p.from != edge) {
                    return Some(self.send_search(p.direction, edge, true));
                }
                self.current = None;
                self.status = SearchStatus::NotFound;
                None
            }
        }
    }

    /// Drops the current match (its text was rewritten, evicted or left the
    /// screen), and with it a status that names one ("Found", "Wrapped").
    pub fn clear_current(&mut self) {
        self.current = None;
        if matches!(self.status, SearchStatus::Found { .. }) {
            self.status = SearchStatus::Idle;
        }
    }

    /// The visible-matches request to send for a viewport whose rows start at
    /// `row_starts`, `cols` wide: one when the viewport, the query or the
    /// regex flag changed since the last, and none is waiting for its answer.
    pub fn visible_request(&mut self, row_starts: &[Pos], cols: u16) -> Option<ClientMsg> {
        if self.query.is_empty() || self.status == SearchStatus::BadQuery || cols == 0 {
            self.visible.clear();
            return None;
        }
        let (&first, &last) = (row_starts.first()?, row_starts.last()?);
        let key = VisibleKey {
            first,
            last,
            cols,
            generation: self.generation,
        };
        if self.visible_sent == Some(key) || self.visible_in_flight.is_some() {
            return None;
        }
        let end = Pos::new(
            last.screen,
            last.line,
            last.offset.saturating_add(u32::from(cols - 1)),
        );
        let id = self.next_request();
        self.visible_sent = Some(key);
        self.visible_in_flight = Some(VisibleInFlight {
            id,
            generation: self.generation,
        });
        Some(ClientMsg::SearchVisible {
            term: self.term,
            request: id,
            query: self.query_from(first, Direction::Forward),
            within: PosRange::new(first, end),
        })
    }

    /// Takes the answer to a visible-matches request; ignored unless it
    /// answers the latest one for the current query. An answer that rows
    /// changed after is still shown (it is newer than what is), and the next
    /// frame asks again.
    pub fn on_matches(&mut self, id: u32, matches: &[PosRange]) {
        let Some(sent) = self.visible_in_flight.filter(|f| f.id == id) else {
            return;
        };
        self.visible_in_flight = None;
        if sent.generation != self.generation {
            // For an older query: the next frame asks again.
            return;
        }
        self.visible.clear();
        self.visible.extend_from_slice(matches);
    }

    /// Rows on the bar's terminal's screen changed: the visible matches are
    /// asked for again at the next frame (once the one in flight, if any,
    /// is answered), even for the same viewport.
    pub fn rows_changed(&mut self) {
        self.visible_sent = None;
    }

    /// Ends the frame: a `Text` after this belongs to no chord the bar used.
    pub fn finish_frame(&mut self) {
        self.suppress_text = false;
    }
}

/// Whether a key press is the paste chord (or Shift+Insert, which pastes
/// too).
fn is_paste(
    key: Key,
    physical: Option<Key>,
    mods: Modifiers,
    bindings: &[(Chord, Action)],
) -> bool {
    crate::shortcuts::match_action(bindings, key, physical, mods) == Some(Action::Paste)
        || (key == Key::Insert && mods.shift && !mods.ctrl && !mods.alt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_protocol::{CaseMode, ScreenView};

    fn t() -> TerminalId {
        TerminalId::from(4)
    }

    fn p(line: u64, offset: u32) -> Pos {
        Pos::new(ScreenView::Primary, line, offset)
    }

    fn r(line: u64, from: u32, to: u32) -> PosRange {
        PosRange::new(p(line, from), p(line, to))
    }

    /// Scrolled back: the viewport ends at line 20, the newest line is 30.
    fn edges() -> SearchEdges {
        SearchEdges {
            start: p(20, u32::MAX),
            newest: p(30, u32::MAX),
            oldest: p(2, 0),
        }
    }

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn text(s: &str) -> Event {
        Event::Text(s.to_owned())
    }

    /// A bar past the frame it opened in.
    fn bar() -> SearchBar {
        let mut b = SearchBar::new(t());
        b.finish_frame();
        b
    }

    fn send(b: &mut SearchBar, ev: &Event) -> BarKey {
        send_at(b, ev, edges())
    }

    fn send_at(b: &mut SearchBar, ev: &Event, edges: SearchEdges) -> BarKey {
        let bindings = jetty_config::default_bindings();
        b.key(
            ev,
            &BarInput {
                bindings: &bindings,
                edges,
            },
        )
    }

    /// The search a result asks to send.
    fn search_of(k: Option<ClientMsg>) -> (u32, SearchQuery) {
        match k {
            Some(ClientMsg::Search {
                term,
                request,
                query,
            }) => {
                assert_eq!(term, t());
                (request, query)
            }
            other => panic!("expected a search, got {other:?}"),
        }
    }

    fn searched(k: BarKey) -> (u32, SearchQuery) {
        match k {
            BarKey::Send(m) => search_of(Some(m)),
            other => panic!("expected a search, got {other:?}"),
        }
    }

    fn type_query(b: &mut SearchBar, q: &str) -> u32 {
        searched(send(b, &text(q))).0
    }

    #[test]
    fn a_reopened_bar_ignores_the_old_bars_answers() {
        let rows = [p(19, 0), p(20, 0)];
        let mut slot = SearchSlot::default();
        slot.open(t());
        let first = slot.bar_mut().unwrap();
        first.finish_frame();
        let old = type_query(first, "x");
        let Some(ClientMsg::SearchVisible { request: old_v, .. }) = first.visible_request(&rows, 5)
        else {
            panic!("expected a visible request");
        };
        // Esc, then Ctrl+Shift+F again on the same terminal.
        slot.close();
        assert!(slot.bar().is_none());
        slot.open(t());
        let bar = slot.bar_mut().unwrap();
        bar.finish_frame();
        let new = type_query(bar, "y");
        assert!(new != old && new != old_v, "ids are not reused");
        assert_eq!(bar.on_result(old, SearchOutcome::NotFound, &edges()), None);
        assert_eq!(bar.status, SearchStatus::Searching);
        assert_eq!(
            bar.on_result(old_v, SearchOutcome::Found(r(1, 0, 0)), &edges()),
            None
        );
        let Some(ClientMsg::SearchVisible { request, .. }) = bar.visible_request(&rows, 5) else {
            panic!("expected a visible request");
        };
        assert!(request != old && request != old_v);
        bar.on_matches(old_v, &[r(19, 0, 0)]);
        assert_eq!(bar.visible.len(), 0, "the old bar's highlights");
        bar.on_matches(request, &[r(20, 0, 0)]);
        assert_eq!(bar.visible, [r(20, 0, 0)]);

        // Opening on the same terminal keeps the bar; on another, a new one
        // that keeps counting.
        slot.open(t());
        assert_eq!(slot.bar().map(|b| b.query.as_str()), Some("y"));
        slot.open(TerminalId::from(9));
        let other = slot.bar_mut().unwrap();
        other.finish_frame();
        let BarKey::Send(ClientMsg::Search { request: z, .. }) = send(other, &text("z")) else {
            panic!("expected a search");
        };
        assert!(z > request, "{z} after {request}");
    }

    #[test]
    fn typing_searches_backward_from_the_bottom() {
        let mut b = bar();
        let (_, q) = searched(send(&mut b, &text("a")));
        assert_eq!(q.pattern, "a");
        assert_eq!(q.from, edges().start);
        assert_eq!(q.direction, Direction::Backward);
        assert_eq!(q.kind, PatternKind::Literal);
        assert_eq!(q.case, CaseMode::Smart);
        assert_eq!(b.status, SearchStatus::Searching);
        let (_, q) = searched(send(&mut b, &text("b")));
        assert_eq!((q.pattern.as_str(), q.from), ("ab", edges().start));
        let (_, q) = searched(send(&mut b, &press(Key::Backspace, Modifiers::NONE)));
        assert_eq!(q.pattern, "a");
        assert_eq!(
            send(&mut b, &press(Key::Backspace, Modifiers::NONE)),
            BarKey::Consumed
        );
        assert_eq!((b.query.as_str(), b.status), ("", SearchStatus::Idle));
        // Nothing left to delete.
        assert_eq!(
            send(&mut b, &press(Key::Backspace, Modifiers::NONE)),
            BarKey::Consumed
        );
    }

    #[test]
    fn enter_and_shift_enter_move_from_the_current_match() {
        let mut b = bar();
        let id = type_query(&mut b, "x");
        b.on_result(id, SearchOutcome::Found(r(18, 4, 4)), &edges());
        assert_eq!(b.current, Some(r(18, 4, 4)));
        assert_eq!(b.status, SearchStatus::Found { wrapped: false });

        let (id, q) = searched(send(&mut b, &press(Key::Enter, Modifiers::NONE)));
        assert_eq!((q.direction, q.from), (Direction::Backward, p(18, 4)));
        b.on_result(id, SearchOutcome::Found(r(9, 0, 0)), &edges());
        assert_eq!(b.current, Some(r(9, 0, 0)));

        let (_, q) = searched(send(&mut b, &press(Key::Enter, Modifiers::SHIFT)));
        assert_eq!((q.direction, q.from), (Direction::Forward, p(9, 0)));
        assert_eq!(q.pattern, "x");
    }

    #[test]
    fn not_found_wraps_once_from_the_edge() {
        let mut b = bar();
        let id = type_query(&mut b, "x");
        b.on_result(id, SearchOutcome::Found(r(18, 4, 4)), &edges());

        // Backward from the current match finds nothing older: once more
        // from the newest line.
        let (id, _) = searched(send(&mut b, &press(Key::Enter, Modifiers::NONE)));
        let (id, q) = search_of(b.on_result(id, SearchOutcome::NotFound, &edges()));
        assert_eq!((q.direction, q.from), (Direction::Backward, edges().newest));
        assert_eq!(b.status, SearchStatus::Searching);
        let shown = b.on_result(id, SearchOutcome::Found(r(27, 1, 1)), &edges());
        assert!(matches!(shown, Some(ClientMsg::ScrollTo { .. })));
        assert_eq!(b.status, SearchStatus::Found { wrapped: true });
        assert_eq!(b.status.text(), "Wrapped");
        assert_eq!(b.current, Some(r(27, 1, 1)));

        // Forward wraps from the oldest position, and only once.
        let (id, _) = searched(send(&mut b, &press(Key::Enter, Modifiers::SHIFT)));
        let (id, q) = search_of(b.on_result(id, SearchOutcome::NotFound, &edges()));
        assert_eq!((q.direction, q.from), (Direction::Forward, edges().oldest));
        assert_eq!(b.on_result(id, SearchOutcome::NotFound, &edges()), None);
        assert_eq!((b.status, b.current), (SearchStatus::NotFound, None));
        assert_eq!(b.status.text(), "No matches");

        // At the live bottom with no current match there is nothing to wrap to.
        let live = SearchEdges {
            start: edges().newest,
            ..edges()
        };
        let mut b = bar();
        let (id, _) = searched(send_at(&mut b, &text("q"), live));
        assert_eq!(b.on_result(id, SearchOutcome::NotFound, &live), None);
        assert_eq!(b.status, SearchStatus::NotFound);

        // Gone drops the current match, then behaves like NotFound.
        let mut b = bar();
        let id = type_query(&mut b, "x");
        b.on_result(id, SearchOutcome::Found(r(18, 4, 4)), &edges());
        let (id, _) = searched(send(&mut b, &press(Key::Enter, Modifiers::NONE)));
        let (_, q) = search_of(b.on_result(id, SearchOutcome::Gone, &edges()));
        assert_eq!(q.from, edges().newest);
        assert_eq!(b.current, None);
    }

    #[test]
    fn typing_while_scrolled_back_wraps_to_newer_text() {
        let mut b = bar();
        let id = type_query(&mut b, "x");
        let (_, q) = search_of(b.on_result(id, SearchOutcome::NotFound, &edges()));
        assert_eq!((q.direction, q.from), (Direction::Backward, edges().newest));
    }

    #[test]
    fn bad_pattern_says_invalid() {
        let mut b = bar();
        send(&mut b, &press(Key::R, Modifiers::ALT));
        b.finish_frame();
        let id = type_query(&mut b, "(");
        b.visible.push(r(19, 0, 0));
        assert_eq!(
            b.on_result(id, SearchOutcome::BadPattern("unclosed".into()), &edges()),
            None
        );
        assert_eq!(b.status, SearchStatus::BadQuery);
        assert_eq!(b.status.text(), "Invalid pattern");
        assert_eq!(b.visible.len(), 0);
        assert_eq!(b.visible_request(&[p(19, 0), p(20, 0)], 5), None);
        // Enter does not resend a pattern known to be bad.
        assert_eq!(
            send(&mut b, &press(Key::Enter, Modifiers::NONE)),
            BarKey::Consumed
        );
    }

    #[test]
    fn results_for_stale_ids_are_ignored() {
        let mut b = bar();
        let old = type_query(&mut b, "a");
        let new = type_query(&mut b, "b");
        assert_eq!(
            b.on_result(old, SearchOutcome::Found(r(5, 0, 0)), &edges()),
            None
        );
        assert_eq!((b.current, b.status), (None, SearchStatus::Searching));
        assert!(
            b.on_result(new, SearchOutcome::Found(r(6, 0, 1)), &edges())
                .is_some()
        );
        assert_eq!(b.current, Some(r(6, 0, 1)));
        // A late duplicate of the answered one changes nothing.
        assert_eq!(
            b.on_result(new, SearchOutcome::Found(r(1, 0, 1)), &edges()),
            None
        );
        assert_eq!(b.current, Some(r(6, 0, 1)));

        // Visible matches: an answer for an older query is dropped.
        let rows = [p(19, 0), p(20, 0)];
        let Some(ClientMsg::SearchVisible { request: v1, .. }) = b.visible_request(&rows, 5) else {
            panic!("expected a visible request");
        };
        type_query(&mut b, "c");
        b.on_matches(v1, &[r(19, 0, 2)]);
        assert!(b.visible.is_empty(), "answer for the query \"ab\"");
        b.on_matches(v1.wrapping_add(100), &[r(19, 0, 2)]);
        assert!(b.visible.is_empty(), "no such request");
        let Some(ClientMsg::SearchVisible { request: v2, .. }) = b.visible_request(&rows, 5) else {
            panic!("the query changed: a new request");
        };
        b.on_matches(v2, &[r(19, 0, 2), r(20, 1, 3)]);
        assert_eq!(b.visible, [r(19, 0, 2), r(20, 1, 3)]);
        b.on_matches(v2, &[r(20, 0, 0)]);
        assert_eq!(b.visible, [r(19, 0, 2), r(20, 1, 3)], "answered already");
    }

    #[test]
    fn search_bar_swallows_typing_and_paste() {
        let mut b = bar();
        let keys = [
            press(Key::A, Modifiers::NONE),
            press(Key::Tab, Modifiers::NONE),
            press(Key::ArrowUp, Modifiers::NONE),
            press(Key::PageUp, Modifiers::SHIFT),
            press(Key::F12, Modifiers::NONE),
            press(Key::C, Modifiers::CTRL),
            press(Key::D, Modifiers::CTRL),
            press(Key::T, Modifiers::CTRL | Modifiers::SHIFT),
            press(Key::Space, Modifiers::CTRL | Modifiers::SHIFT),
            Event::Key {
                key: Key::A,
                physical_key: Some(Key::A),
                pressed: false,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
        ];
        for ev in &keys {
            assert_eq!(send(&mut b, ev), BarKey::Consumed, "{ev:?}");
            b.finish_frame();
        }
        assert_eq!(b.query, "");

        // Typed text and pasted text go into the query.
        let (_, q) = searched(send(&mut b, &text("ls")));
        assert_eq!(q.pattern, "ls");
        let (_, q) = searched(send(&mut b, &Event::Paste(" -la\n".into())));
        assert_eq!(q.pattern, "ls -la", "control characters are dropped");

        // The paste chord asks for the clipboard; its own text is dropped.
        assert_eq!(
            send(&mut b, &press(Key::V, Modifiers::CTRL | Modifiers::SHIFT)),
            BarKey::Paste
        );
        assert_eq!(send(&mut b, &text("V")), BarKey::Consumed);
        assert_eq!(b.query, "ls -la");
        b.finish_frame();

        // A Ctrl chord's text never lands in the query either.
        assert_eq!(
            send(&mut b, &press(Key::C, Modifiers::CTRL)),
            BarKey::Consumed
        );
        assert_eq!(send(&mut b, &text("c")), BarKey::Consumed);
        assert_eq!(b.query, "ls -la");

        // The text of the chord that opened the bar is dropped too.
        let mut fresh = SearchBar::new(t());
        assert_eq!(send(&mut fresh, &text("F")), BarKey::Consumed);
        assert_eq!(fresh.query, "");

        assert_eq!(
            send(&mut b, &press(Key::Escape, Modifiers::NONE)),
            BarKey::Close
        );
    }

    #[test]
    fn find_chord_closes_the_bar_and_copy_chord_copies() {
        let mut b = bar();
        type_query(&mut b, "x");
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        assert_eq!(send(&mut b, &press(Key::C, ctrl_shift)), BarKey::Copy);
        assert_eq!(send(&mut b, &text("C")), BarKey::Consumed);
        assert_eq!(b.query, "x", "the copy chord types nothing");
        b.finish_frame();
        assert_eq!(send(&mut b, &press(Key::F, ctrl_shift)), BarKey::Close);
    }

    #[test]
    fn query_is_capped() {
        let mut b = bar();
        let full = "a".repeat(MAX_SEARCH_PATTERN + 10);
        let (_, q) = searched(send(&mut b, &Event::Paste(full)));
        assert_eq!(q.pattern.len(), MAX_SEARCH_PATTERN);
        assert_eq!(send(&mut b, &text("b")), BarKey::Consumed);
        assert_eq!(b.query.len(), MAX_SEARCH_PATTERN);

        // A character that does not fit whole is not split.
        let mut b = bar();
        send(&mut b, &Event::Paste("a".repeat(MAX_SEARCH_PATTERN - 1)));
        assert_eq!(send(&mut b, &text("é")), BarKey::Consumed);
        assert_eq!(b.query.len(), MAX_SEARCH_PATTERN - 1);
    }

    #[test]
    fn alt_r_toggles_regex() {
        let mut b = bar();
        // With no query it only flips the flag.
        assert_eq!(
            send(&mut b, &press(Key::R, Modifiers::ALT)),
            BarKey::Consumed
        );
        assert!(b.regex);
        send(&mut b, &press(Key::R, Modifiers::ALT));
        assert!(!b.regex);
        b.finish_frame();

        let (_, q) = searched(send(&mut b, &text("a.b")));
        assert_eq!(q.kind, PatternKind::Literal);
        let (_, q) = searched(send(&mut b, &press(Key::R, Modifiers::ALT)));
        assert_eq!((q.kind, q.from), (PatternKind::Regex, edges().start));
        assert!(b.regex);
        // The platform's text for Alt+R is not typed.
        assert_eq!(send(&mut b, &text("r")), BarKey::Consumed);
        assert_eq!(b.query, "a.b");
        b.finish_frame();
        let (_, q) = searched(send(&mut b, &press(Key::R, Modifiers::ALT)));
        assert_eq!(q.kind, PatternKind::Literal);
    }

    #[test]
    fn found_asks_to_scroll_to_it() {
        let mut b = bar();
        let id = type_query(&mut b, "x");
        assert_eq!(
            b.on_result(id, SearchOutcome::Found(r(12, 3, 5)), &edges()),
            Some(ClientMsg::ScrollTo {
                term: t(),
                at: p(12, 3)
            })
        );
    }

    #[test]
    fn visible_request_follows_viewport_changes() {
        let mut b = bar();
        let rows = [p(19, 0), p(19, 5), p(20, 0)];
        assert_eq!(b.visible_request(&rows, 5), None, "no query");
        type_query(&mut b, "a");
        let Some(ClientMsg::SearchVisible {
            term,
            request,
            query,
            within,
        }) = b.visible_request(&rows, 5)
        else {
            panic!("expected a visible request");
        };
        assert_eq!(term, t());
        assert_eq!(query.pattern, "a");
        assert_eq!(within, PosRange::new(p(19, 0), p(20, 4)));
        assert_eq!(b.visible_request(&rows, 5), None, "unchanged");
        // Scrolled while the first is in flight: wait for its answer.
        let moved = [p(18, 0), p(19, 0), p(19, 5)];
        assert_eq!(b.visible_request(&moved, 5), None, "one in flight");
        b.on_matches(request, &[r(19, 1, 1)]);
        assert_eq!(b.visible, [r(19, 1, 1)], "positions stay valid");
        let Some(ClientMsg::SearchVisible {
            request, within, ..
        }) = b.visible_request(&moved, 5)
        else {
            panic!("the viewport moved");
        };
        assert_eq!(within, PosRange::new(p(18, 0), p(19, 9)));
        b.on_matches(request, &[]);
        assert_eq!(b.visible.len(), 0);
        assert_eq!(b.visible_request(&moved, 5), None, "unchanged");
        // A width change is a new viewport.
        let Some(ClientMsg::SearchVisible { within, .. }) = b.visible_request(&moved, 8) else {
            panic!("the width changed");
        };
        assert_eq!(within.end, p(19, 12));
        // No rows, no request.
        assert_eq!(b.visible_request(&[], 8), None);
    }

    #[test]
    fn changed_rows_ask_for_the_visible_matches_again() {
        let mut b = bar();
        let rows = [p(19, 0), p(20, 0)];
        type_query(&mut b, "a");
        let Some(ClientMsg::SearchVisible { request, .. }) = b.visible_request(&rows, 5) else {
            panic!("expected a visible request");
        };
        b.on_matches(request, &[r(19, 0, 0)]);
        assert_eq!(b.visible_request(&rows, 5), None, "unchanged");
        // A program rewrote rows on screen: the same viewport is asked again.
        b.rows_changed();
        let Some(ClientMsg::SearchVisible { request, .. }) = b.visible_request(&rows, 5) else {
            panic!("rows changed: a new request");
        };
        b.rows_changed();
        assert_eq!(b.visible_request(&rows, 5), None, "one in flight");
        // The answer an update overtook is still newer than what is shown; the
        // next frame asks again for the update.
        b.on_matches(request, &[r(20, 1, 1)]);
        assert_eq!(b.visible, [r(20, 1, 1)]);
        let Some(ClientMsg::SearchVisible { request, .. }) = b.visible_request(&rows, 5) else {
            panic!("the update after the request: asked again");
        };
        b.on_matches(request, &[]);
        assert_eq!(b.visible_request(&rows, 5), None, "settled");
    }

    #[test]
    fn edges_start_at_the_last_row_and_wrap_from_the_live_bottom() {
        let rows = [p(10, 0), p(11, 0)];
        let e = SearchEdges::of(&rows, Some(p(40, 80)), p(1, 0)).unwrap();
        assert_eq!(e.start, p(11, u32::MAX));
        assert_eq!(e.newest, p(40, u32::MAX));
        assert_eq!(e.oldest, p(1, 0));
        // No live update seen, or one on another screen: the viewport's end.
        let e = SearchEdges::of(&rows, None, p(1, 0)).unwrap();
        assert_eq!(e.newest, p(11, u32::MAX));
        let alt = Pos::new(ScreenView::Alternate, 3, 0);
        assert_eq!(
            SearchEdges::of(&rows, Some(alt), p(1, 0)).unwrap().newest,
            p(11, u32::MAX)
        );
        assert_eq!(SearchEdges::of(&[], None, p(1, 0)), None);
    }
}
