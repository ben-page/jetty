//! The search bar in the window: opening and ending it (one mode at a time,
//! R-B4), giving it every input event while it is open, routing the
//! server's answers to it, asking for the viewport's matches, filling the
//! grids' highlights, and drawing it over its terminal's pane (an overlay:
//! it never resizes the panes). The model is [`crate::search`].

use egui::{Event, RichText, Ui};
use jetty_protocol::{Pos, PosRange, SearchOutcome, TermUpdate, TerminalId};
use jetty_render::SelRange;

use super::ClientApp;
use super::modes::mode_ends;
use crate::search::{BarInput, BarKey, SearchBar, SearchEdges};
use crate::term_view::{TermView, range_cells};

/// The most characters of the query the bar shows (its end, where typing
/// happens).
const SHOWN_QUERY_CHARS: usize = 48;

impl ClientApp {
    /// Opens the search bar on `term`, ending the other modes (R-B4); an
    /// open bar on `term` keeps its query.
    pub(super) fn open_search(&mut self, term: TerminalId) {
        if self.search.bar().is_some_and(|b| b.term == term) {
            return;
        }
        self.end_modes();
        self.search.open(term);
    }

    /// Ends the search bar when its terminal no longer has the keyboard (it
    /// closed, or another pane or tab took over), a dialog or the Overview
    /// opened, or the window lost focus.
    pub(super) fn end_stale_search(&mut self) {
        let Some(bar) = self.search.bar() else { return };
        let focused = self.ctx.input(|i| i.focused);
        if mode_ends(
            bar.term,
            self.key_target(),
            self.dialog.is_open(),
            focused,
            self.overview.is_some(),
        ) {
            self.search.close();
        }
    }

    /// Gives `ev` to the search bar: `true` while the bar is open (it takes
    /// every event, so none reaches a terminal or a shortcut).
    pub(super) fn search_event(&mut self, ev: &Event) -> bool {
        let Some(bar) = self.search.bar_mut() else {
            return false;
        };
        let input = BarInput {
            bindings: &self.bindings,
            edges: edges_of(self.terms.get(&bar.term)),
        };
        let outcome = bar.key(ev, &input);
        self.pending_paste = pending_paste_after(ev, self.pending_paste);
        match outcome {
            BarKey::Consumed => {}
            BarKey::Send(msg) => self.send(msg),
            BarKey::Paste => self
                .ctx
                .send_viewport_cmd(egui::ViewportCommand::RequestPaste),
            BarKey::Close => self.search.close(),
            BarKey::Copy => self.copy(),
        }
        true
    }

    /// Ends the frame for the search bar.
    pub(super) fn finish_search_frame(&mut self) {
        if let Some(bar) = self.search.bar_mut() {
            bar.finish_frame();
        }
    }

    /// Takes the answer to a search (and sends the wrap or the reveal it
    /// asks for).
    pub(super) fn search_result(&mut self, term: TerminalId, request: u32, outcome: SearchOutcome) {
        let edges = edges_of(self.terms.get(&term));
        let Some(bar) = self.search.bar_mut().filter(|b| b.term == term) else {
            return;
        };
        if let Some(msg) = bar.on_result(request, outcome, &edges) {
            self.send(msg);
        }
    }

    /// Before update `u` is applied: keeps the search bar of its terminal in
    /// step with it (see [`bar_updated`]).
    pub(super) fn search_updated(&mut self, u: &TermUpdate) {
        let Some(bar) = self.search.bar_mut().filter(|b| b.term == u.term) else {
            return;
        };
        if let Some(view) = self.terms.get_mut(&u.term) {
            bar_updated(bar, view, u);
        }
    }

    /// Takes the visible matches the server found.
    pub(super) fn search_matches(&mut self, term: TerminalId, request: u32, matches: &[PosRange]) {
        if let Some(bar) = self.search.bar_mut().filter(|b| b.term == term) {
            bar.on_matches(request, matches);
        }
    }

    /// Asks for the viewport's matches when it changed, and shows the bar's
    /// matches in its terminal's grid (clearing them elsewhere).
    pub(super) fn update_search_highlights(&mut self) {
        let msg = self.search.bar_mut().and_then(|bar| {
            let v = self.terms.get(&bar.term)?;
            bar.visible_request(&v.row_starts, v.grid.cols())
        });
        if let Some(msg) = msg {
            self.send(msg);
        }
        let bar = self.search.bar();
        for (t, v) in &mut self.terms {
            let g = &mut v.grid;
            let cols = g.cols();
            let current = &mut g.search_current;
            map_highlights(
                bar.filter(|b| b.term == *t),
                &v.row_starts,
                cols,
                current,
                &mut g.search_matches,
            );
        }
    }

    /// Draws the search bar at its pane's top-right corner.
    pub(super) fn draw_search_bar(&self, ui: &Ui) {
        let Some(bar) = self.search.bar() else { return };
        self.pane_overlay(ui, bar.term, "jetty-search-bar", |ui| {
            ui.horizontal(|ui| {
                ui.label("Find");
                let (cut, tail) = query_tail(&bar.query, SHOWN_QUERY_CHARS);
                let ellipsis = if cut { "…" } else { "" };
                ui.label(RichText::new(format!("{ellipsis}{tail}\u{258f}")).monospace());
                if bar.regex {
                    ui.label(RichText::new(".*").monospace().strong());
                }
                let status = bar.status.text();
                if !status.is_empty() {
                    ui.weak(status);
                }
            });
        });
    }
}

/// Keeps `bar` in step with update `u` to its terminal, before `u` is
/// applied to `view`: the current match goes when its text was rewritten in
/// place, evicted or left the screen (the rule selections follow,
/// [`TermView::range_survives`]), and any changed row on screen asks for the
/// visible matches again.
pub(super) fn bar_updated(bar: &mut SearchBar, view: &mut TermView, u: &TermUpdate) {
    if bar.current.is_some_and(|c| !view.range_survives(c, u)) {
        bar.clear_current();
    }
    if u.changed.iter().any(|r| r.index < u.rows) {
        bar.rows_changed();
    }
}

/// The paste still owed to a terminal after the search bar or select mode
/// took `ev`: none once the mode took a paste (the clipboard text was asked
/// for, from the menu or the paste chord, while the mode was on; the bar put
/// it into the query, select mode dropped it).
pub(super) fn pending_paste_after(ev: &Event, pending: Option<TerminalId>) -> Option<TerminalId> {
    if matches!(ev, Event::Paste(_)) {
        None
    } else {
        pending
    }
}

/// Where searches in `view` start and wrap; a view with no screen yet gives
/// the default position for each (the server answers `NotFound` or `Gone`).
fn edges_of(view: Option<&TermView>) -> SearchEdges {
    view.and_then(|v| SearchEdges::of(&v.row_starts, v.live_bottom, v.oldest))
        .unwrap_or(SearchEdges {
            start: Pos::default(),
            newest: Pos::default(),
            oldest: Pos::default(),
        })
}

/// Fills a grid's highlights from `bar` (the bar of this grid's terminal, if
/// any) for a viewport whose rows start at `row_starts`, `cols` wide: the
/// current match into `current`, the visible matches into `others`
/// (cleared first, its allocation kept). Matches outside the viewport give
/// nothing.
pub(super) fn map_highlights(
    bar: Option<&SearchBar>,
    row_starts: &[Pos],
    cols: u16,
    current: &mut Option<SelRange>,
    others: &mut Vec<SelRange>,
) {
    others.clear();
    let Some(bar) = bar else {
        *current = None;
        return;
    };
    *current = bar.current.and_then(|r| range_cells(r, row_starts, cols));
    others.extend(
        bar.visible
            .iter()
            .filter_map(|r| range_cells(*r, row_starts, cols)),
    );
}

/// The end of `query` the bar shows: at most `max` characters, and whether
/// any were cut from the front.
fn query_tail(query: &str, max: usize) -> (bool, &str) {
    match query.char_indices().rev().nth(max.saturating_sub(1)) {
        Some((i, _)) if i > 0 => (true, &query[i..]),
        _ => (false, query),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_protocol::{ClientMsg, EncodedRow, Run, ScreenView};

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    fn p(line: u64, offset: u32) -> Pos {
        Pos::new(ScreenView::Primary, line, offset)
    }

    #[test]
    fn highlight_maps_matches_to_rows() {
        // Three 5-column rows: line 7 wraps onto a second row.
        let rows = [p(7, 0), p(7, 5), p(8, 0)];
        let mut bar = SearchBar::new(t(1));
        bar.current = Some(PosRange::new(p(7, 3), p(7, 6)));
        bar.visible = vec![
            PosRange::new(p(7, 3), p(7, 6)),
            PosRange::new(p(8, 2), p(8, 2)),
            // Above the viewport.
            PosRange::new(p(5, 0), p(5, 2)),
        ];
        let mut current = None;
        let mut others = Vec::new();
        map_highlights(Some(&bar), &rows, 5, &mut current, &mut others);
        let cells = |start, end| SelRange {
            start,
            end,
            block: false,
        };
        assert_eq!(current, Some(cells((0, 3), (1, 1))));
        assert_eq!(others, [cells((0, 3), (1, 1)), cells((2, 2), (2, 2))]);

        // A current match above the viewport shows nothing.
        bar.current = Some(PosRange::new(p(2, 0), p(2, 1)));
        map_highlights(Some(&bar), &rows, 5, &mut current, &mut others);
        assert_eq!(current, None);
        assert_eq!(others.len(), 2);

        // No bar on this terminal: cleared, allocation kept.
        let kept = others.capacity();
        map_highlights(None, &rows, 5, &mut current, &mut others);
        assert_eq!((current, others.len()), (None, 0));
        assert_eq!(others.capacity(), kept);
    }

    /// A 5-column update of two rows starting at lines 7 and 8 holding `texts`.
    fn update(full: bool, texts: &[(u16, &str)]) -> TermUpdate {
        let mut u = TermUpdate::default();
        u.term = t(1);
        u.cols = 5;
        u.rows = 2;
        u.full = full;
        u.row_starts = vec![p(7, 0), p(8, 0)];
        u.changed = texts
            .iter()
            .map(|&(index, text)| {
                let mut run = Run::default();
                run.text = text.into();
                let mut row = EncodedRow::default();
                row.index = index;
                row.runs = vec![run];
                row
            })
            .collect();
        u
    }

    #[test]
    fn highlights_follow_text_a_program_rewrites() {
        let mut v = TermView::default();
        v.apply(&update(true, &[(0, "abcde"), (1, "fghij")]));
        let bindings = jetty_config::default_bindings();
        let input = BarInput {
            bindings: &bindings,
            edges: edges_of(Some(&v)),
        };
        let mut bar = SearchBar::new(t(1));
        bar.finish_frame();
        let _ = bar.key(&Event::Text("gh".into()), &input);
        let Some(ClientMsg::SearchVisible { request, .. }) = bar.visible_request(&v.row_starts, 5)
        else {
            panic!("expected a visible request");
        };
        bar.on_matches(request, &[PosRange::new(p(8, 1), p(8, 2))]);
        bar.current = Some(PosRange::new(p(8, 1), p(8, 2)));

        // Output elsewhere keeps the current match; any changed row asks again.
        let u = update(false, &[(0, "abcdX")]);
        bar_updated(&mut bar, &mut v, &u);
        v.apply(&u);
        assert!(bar.current.is_some());
        let Some(ClientMsg::SearchVisible { request, .. }) = bar.visible_request(&v.row_starts, 5)
        else {
            panic!("a changed row asks again");
        };
        bar.on_matches(request, &[PosRange::new(p(8, 1), p(8, 2))]);

        // The match's own text rewritten in place: the current match goes.
        let u = update(false, &[(1, "fXhij")]);
        bar_updated(&mut bar, &mut v, &u);
        v.apply(&u);
        assert_eq!(bar.current, None);
        let Some(ClientMsg::SearchVisible { request, .. }) = bar.visible_request(&v.row_starts, 5)
        else {
            panic!("a changed row asks again");
        };
        bar.on_matches(request, &[]);

        // An update with no changed row asks nothing.
        let u = update(false, &[]);
        bar_updated(&mut bar, &mut v, &u);
        v.apply(&u);
        assert_eq!(bar.visible_request(&v.row_starts, 5), None);
    }

    /// The request id of the search `m` sends.
    fn search_id(m: Option<ClientMsg>) -> u32 {
        match m {
            Some(ClientMsg::Search { request, .. }) => request,
            other => panic!("expected a search, got {other:?}"),
        }
    }

    #[test]
    fn clearing_the_current_match_clears_the_status() {
        use crate::search::SearchStatus;
        let bindings = jetty_config::default_bindings();
        let gh = PosRange::new(p(8, 1), p(8, 2));
        for wrapped in [false, true] {
            let mut v = TermView::default();
            v.apply(&update(true, &[(0, "abcde"), (1, "fghij")]));
            let input = BarInput {
                bindings: &bindings,
                edges: edges_of(Some(&v)),
            };
            let mut bar = SearchBar::new(t(1));
            bar.finish_frame();
            let BarKey::Send(m) = bar.key(&Event::Text("gh".into()), &input) else {
                panic!("typing searches");
            };
            let id = search_id(Some(m));
            let _ = bar.on_result(id, SearchOutcome::Found(gh), &input.edges);
            if wrapped {
                // Enter finds nothing older: the search wraps to the bottom
                // and finds the same match.
                let enter = Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                };
                let BarKey::Send(m) = bar.key(&enter, &input) else {
                    panic!("Enter searches");
                };
                let id = search_id(Some(m));
                let id = search_id(bar.on_result(id, SearchOutcome::NotFound, &input.edges));
                let _ = bar.on_result(id, SearchOutcome::Found(gh), &input.edges);
            }
            assert_eq!(bar.status, SearchStatus::Found { wrapped });

            // Output elsewhere keeps the match and what the bar says of it.
            let u = update(false, &[(0, "abcdX")]);
            bar_updated(&mut bar, &mut v, &u);
            v.apply(&u);
            assert_eq!(
                (bar.current, bar.status),
                (Some(gh), SearchStatus::Found { wrapped })
            );

            // The match's own text rewritten: the match and its status go.
            let u = update(false, &[(1, "fXhij")]);
            bar_updated(&mut bar, &mut v, &u);
            v.apply(&u);
            assert_eq!(bar.current, None);
            assert!(
                !matches!(bar.status, SearchStatus::Found { .. }),
                "{:?} names a match that is gone",
                bar.status
            );
            assert_eq!(bar.status.text(), "", "wrapped: {wrapped}");
        }
    }

    #[test]
    fn a_paste_the_bar_took_is_owed_to_no_terminal() {
        let pending = Some(t(1));
        assert_eq!(
            pending_paste_after(&Event::Paste("text".into()), pending),
            None
        );
        assert_eq!(
            pending_paste_after(&Event::Text("a".into()), pending),
            pending
        );
        assert_eq!(pending_paste_after(&Event::Paste("x".into()), None), None);
    }

    #[test]
    fn the_bar_shows_the_end_of_a_long_query() {
        assert_eq!(query_tail("abc", 5), (false, "abc"));
        assert_eq!(query_tail("abcdef", 3), (true, "def"));
        assert_eq!(query_tail("ééé", 3), (false, "ééé"));
        assert_eq!(query_tail("aééé", 2), (true, "éé"));
        assert_eq!(query_tail("", 3), (false, ""));
    }
}
