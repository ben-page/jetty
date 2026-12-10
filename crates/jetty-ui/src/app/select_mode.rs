//! Select mode in the window: entering and ending it (one mode at a time),
//! giving it every input event while it is on, applying its rows
//! owed after a scroll, drawing its cursor over the program's, and the hint
//! over its terminal's pane (an overlay: it never resizes the panes). The
//! model is [`crate::select_mode`].

use egui::{Event, Ui};
use jetty_protocol::{ClientMsg, CursorShape, CursorView, Pos, TerminalId};

use super::modes::mode_ends;
use super::search::pending_paste_after;
use super::{ClientApp, CopyTarget};
use crate::select_mode::{MarkInput, MarkMode, MarkOutcome, MarkView, start_pos};
use crate::term_view::TermView;
use crate::term_view::cell_of;

/// The hint shown over the pane while select mode is on.
const HINT: &str = "Select Mode — arrows move, Shift extends, Enter copies, Esc exits";

impl ClientApp {
    /// Turns select mode on in `term`, ending the other modes, with
    /// its cursor on the terminal cursor's cell (or the last row's start
    /// when that is hidden or off screen). On already, or with no screen to
    /// select from yet, nothing changes.
    pub(super) fn enter_select_mode(&mut self, term: TerminalId) {
        if self.select.as_ref().is_some_and(|m| m.term == term) {
            return;
        }
        let Some(v) = self.terms.get(&term) else {
            return;
        };
        let c = v.program_cursor;
        let at = c.visible.then_some((c.row, c.col));
        let Some(start) = start_pos(&v.row_starts, v.grid.cols(), at) else {
            return;
        };
        self.end_modes();
        self.pending_span = None;
        // A drag still under way would fight the mode over the selection.
        self.sel_drag = None;
        self.select = Some(MarkMode::new(term, start));
        self.selection = None;
    }

    /// Ends select mode when its terminal no longer has the keyboard (it
    /// closed, or another pane or tab took over), a dialog or the Overview
    /// opened, the window lost focus, or the cursor's text left the screen
    /// (a screen switch or eviction).
    pub(super) fn end_stale_select_mode(&mut self) {
        let Some(mode) = &self.select else { return };
        let focused = self.ctx.input(|i| i.focused);
        let view = self
            .terms
            .get(&mode.term)
            .map(|v| mark_view(v, &self.settings.selection.word_chars));
        if select_mode_ends(
            mode,
            self.key_target(),
            view.as_ref(),
            self.dialog.is_open(),
            focused,
            self.overview.is_some(),
        ) {
            self.leave_select_mode();
        }
    }

    /// Gives `ev` to select mode: `true` while the mode is on (it takes
    /// every event, so none reaches a terminal or a shortcut).
    pub(super) fn select_event(&mut self, ev: &Event) -> bool {
        let Some(mode) = self.select.as_mut() else {
            return false;
        };
        self.pending_paste = pending_paste_after(ev, self.pending_paste);
        let term = mode.term;
        let Some(v) = self.terms.get(&term) else {
            self.leave_select_mode();
            return true;
        };
        let input = MarkInput {
            bindings: &self.bindings,
            view: mark_view(v, &self.settings.selection.word_chars),
            now: self.ctx.input(|i| i.time),
        };
        let outcome = mode.key(ev, &input);
        self.carry_out_select(term, outcome);
        true
    }

    /// After an update to `term` was applied: lets select mode apply the
    /// moves it owes (or ask for the scroll or reveal they still need), and
    /// keeps the selection in step: with the window's selection gone (the
    /// update dropped it because a program rewrote its text, the screen
    /// switched or its text was evicted), the mode's anchor goes too. A
    /// queued Shift move (one that waited on a scroll) then takes a new
    /// anchor where the cursor is when it runs, so the selection starts
    /// again from there.
    pub(super) fn select_mode_updated(&mut self, term: TerminalId) {
        let Some(mode) = self.select.as_mut().filter(|m| m.term == term) else {
            return;
        };
        let Some(v) = self.terms.get(&term) else {
            return;
        };
        if mode.anchor.is_some() && self.selection.is_none() {
            mode.anchor = None;
        }
        let outcome = mode.on_view(
            &mark_view(v, &self.settings.selection.word_chars),
            self.ctx.input(|i| i.time),
        );
        self.carry_out_select(term, outcome);
    }

    /// Once a frame: a scroll or reveal select mode is waiting on that has
    /// passed its deadline expires; a frame is asked for at the
    /// next deadline, so expiry needs no input.
    pub(super) fn tick_select_mode(&mut self) {
        let Some(mode) = self.select.as_mut() else {
            return;
        };
        let term = mode.term;
        let Some(v) = self.terms.get(&term) else {
            return;
        };
        let now = self.ctx.input(|i| i.time);
        let outcome = mode.tick(&mark_view(v, &self.settings.selection.word_chars), now);
        let deadline = mode.deadline();
        self.carry_out_select(term, outcome);
        if let Some(at) = deadline {
            let wait = (at - now).max(0.0);
            self.ctx
                .request_repaint_after(std::time::Duration::from_secs_f64(wait));
        }
    }

    /// The user scrolled `term`'s viewport (the wheel): a scroll or reveal
    /// select mode is waiting on settles now, so the mode never scrolls
    /// against the user.
    pub(super) fn select_mode_wheel(&mut self, term: TerminalId) {
        let Some(mode) = self.select.as_mut().filter(|m| m.term == term) else {
            return;
        };
        let Some(v) = self.terms.get(&term) else {
            return;
        };
        let outcome = mode.viewport_moved(&mark_view(v, &self.settings.selection.word_chars));
        self.carry_out_select(term, outcome);
    }

    /// Does what select mode asked for: shows its selection, scrolls or
    /// reveals its cursor, copies, or leaves.
    fn carry_out_select(&mut self, term: TerminalId, outcome: MarkOutcome) {
        let selection = self.select.as_ref().and_then(MarkMode::selection);
        match outcome {
            MarkOutcome::Consumed => {}
            MarkOutcome::Moved => self.selection = selection,
            MarkOutcome::Scroll(rows) => {
                self.selection = selection;
                self.scroll(term, Some(rows));
            }
            MarkOutcome::Reveal(at) => {
                self.selection = selection;
                self.send(ClientMsg::ScrollTo { term, at });
            }
            MarkOutcome::Copy(sel) => {
                self.request_text(&sel, CopyTarget::Clipboard);
                self.leave_select_mode();
            }
            MarkOutcome::Exit => self.leave_select_mode(),
        }
    }

    /// A pointer press in a pane ends select mode, dropping its selection:
    /// the mouse takes over.
    pub(super) fn end_select_mode_on_press(&mut self) {
        self.leave_select_mode();
    }

    /// Leaves select mode, dropping its selection (every way out does: Esc,
    /// a copy, a press, a mode ending it, focus loss).
    fn leave_select_mode(&mut self) {
        if self.select.take().is_some() {
            self.selection = None;
        }
    }

    /// Draws select mode's cursor over its terminal's grid, and every other
    /// terminal's own cursor (the program's, which the mode never changes;
    /// the input method's caret while a preedit is drawn there).
    pub(super) fn update_select_cursor(&mut self) {
        let mode = self.select.as_ref();
        for (t, v) in &mut self.terms {
            match mode.filter(|m| m.term == *t) {
                Some(m) => v.grid.cursor = mode_cursor(m.cursor, &v.row_starts, v.grid.cols()),
                // The preedit overlay put the cursor at the caret.
                None if v.preedit_drawn() => {}
                None => v.grid.cursor = v.program_cursor,
            }
        }
    }

    /// Draws the hint at its pane's top-right corner.
    pub(super) fn draw_select_hint(&self, ui: &Ui) {
        let Some(mode) = &self.select else { return };
        self.pane_overlay(ui, mode.term, "jetty-select-hint", |ui| {
            ui.label(HINT);
        });
    }
}

/// What select mode reads of `v`, with the configured word characters.
fn mark_view<'a>(v: &'a TermView, word_chars: &'a str) -> MarkView<'a> {
    MarkView {
        row_starts: &v.row_starts,
        cols: v.grid.cols(),
        cells: v.grid.cells(),
        display_offset: v.display_offset,
        history: v.history,
        oldest: v.oldest,
        word_chars,
    }
}

/// Select mode's cursor at `pos` as the grid draws it: a block on its cell,
/// hidden when the cell is not on screen.
fn mode_cursor(pos: Pos, row_starts: &[Pos], cols: u16) -> CursorView {
    let mut c = CursorView::default();
    c.shape = CursorShape::Block;
    if let Some((row, col)) = cell_of(pos, row_starts, cols) {
        c.row = row;
        c.col = col;
        c.visible = true;
    }
    c
}

/// Whether select mode `mode` ends: as every mode does ([`mode_ends`]), or
/// its terminal has no view, or the cursor's text is gone from the view (the
/// screen switched, or the text was evicted).
pub(super) fn select_mode_ends(
    mode: &MarkMode,
    key_target: Option<TerminalId>,
    view: Option<&MarkView<'_>>,
    dialog_open: bool,
    window_focused: bool,
    overview_open: bool,
) -> bool {
    mode_ends(
        mode.term,
        key_target,
        dialog_open,
        window_focused,
        overview_open,
    ) || view.is_none_or(|v| mode.text_gone(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_protocol::{Pos, ScreenView};

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    fn p(line: u64, offset: u32) -> Pos {
        Pos::new(ScreenView::Primary, line, offset)
    }

    #[test]
    fn select_mode_ends_on_dialog_focus_loss_screen_switch_and_terminal_change() {
        let mode = MarkMode::new(t(1), p(5, 2));
        let rows = [p(4, 0), p(5, 0), p(6, 0)];
        let view = MarkView {
            row_starts: &rows,
            cols: 10,
            cells: &[],
            display_offset: 0,
            history: 0,
            oldest: p(0, 0),
            word_chars: "",
        };
        let v = Some(&view);
        assert!(!select_mode_ends(&mode, Some(t(1)), v, false, true, false));
        assert!(
            select_mode_ends(&mode, Some(t(1)), v, true, true, false),
            "dialog"
        );
        assert!(
            select_mode_ends(&mode, Some(t(1)), v, false, false, false),
            "focus"
        );
        assert!(
            select_mode_ends(&mode, Some(t(1)), v, false, true, true),
            "Overview"
        );
        assert!(
            select_mode_ends(&mode, Some(t(2)), v, false, true, false),
            "another pane or tab has the keyboard"
        );
        assert!(
            select_mode_ends(&mode, None, v, false, true, false),
            "terminal gone"
        );
        assert!(
            select_mode_ends(&mode, Some(t(1)), None, false, true, false),
            "no view"
        );
        let alt: Vec<Pos> = (0..3)
            .map(|l| Pos::new(ScreenView::Alternate, l, 0))
            .collect();
        let switched = MarkView {
            row_starts: &alt,
            ..view
        };
        assert!(
            select_mode_ends(&mode, Some(t(1)), Some(&switched), false, true, false),
            "screen switch"
        );
        let evicted = MarkView {
            oldest: p(6, 0),
            ..view
        };
        assert!(
            select_mode_ends(&mode, Some(t(1)), Some(&evicted), false, true, false),
            "text evicted"
        );
    }

    #[test]
    fn mode_cursor_is_a_block_on_its_cell_or_hidden() {
        let rows = [p(4, 0), p(5, 0), p(6, 0)];
        let c = mode_cursor(p(5, 3), &rows, 10);
        assert_eq!(
            (c.row, c.col, c.visible, c.shape),
            (1, 3, true, CursorShape::Block)
        );
        assert!(!mode_cursor(p(9, 0), &rows, 10).visible, "off screen");
    }
}
