//! Mouse input over the panes: focus on click, selection (click, drag,
//! double-click word, triple-click line), mouse reporting to programs that
//! ask for it (Shift forces a selection instead), the wheel, and dragging
//! separators, the scratch terminal's bottom edge and scrollbar thumbs (a
//! press on a pane's scrollbar lane is the bar's, see `scrollbar_view`). The
//! scratch terminal, when shown, is the topmost pane.

use egui::{CursorIcon, Event, LayerId, Modifiers, MouseWheelUnit, PointerButton, Pos2, Vec2};
use jetty_config::SettingChange;
use jetty_protocol::{
    ClientMsg, LayoutNode, MouseEvent, MouseKind, MouseMode, Pos, TabId, TerminalId,
};

use super::activity_view::min_grid_width;
use super::{ClientApp, CopyTarget, PanelDrag, ReportedPress, SepDrag};
use crate::input::mouse_mods;
use crate::input_router::{WheelAction, cell_at, middle_paste_target, wheel_action};
use crate::panes::{Separator, drag_ratio, panel_edge, panel_width_at};
use crate::selection::{SelKind, Selection};

/// Mouse report button for "no button held" on motion events.
const NO_BUTTON: u8 = 3;

impl ClientApp {
    /// Handles this frame's pointer events. `layer` is the panes' layer; a
    /// press over anything drawn above it (a menu, a popup) is not ours.
    pub(super) fn pointer(&mut self, layer: LayerId) {
        // The Overview covers the panes; the preview takes no mouse input.
        if self.dialog.is_some() || self.overview.is_some() {
            self.sel_drag = None;
            self.end_drags();
            return;
        }
        let (time, mods, hover, primary_down) = self.ctx.input(|i| {
            (
                i.time,
                i.modifiers,
                i.pointer.hover_pos(),
                i.pointer.primary_down(),
            )
        });
        // A lost release or lost focus ends every drag as a release would.
        // A release in this pass is left to its event, in order after any
        // motion before it (egui already counts that button as up).
        let focus_lost = self
            .events
            .iter()
            .any(|e| matches!(e, Event::WindowFocused(false)));
        let released = self.events.iter().any(|e| {
            matches!(
                e,
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                }
            )
        });
        if (!primary_down && !released) || focus_lost {
            self.end_drags();
        }
        let events = std::mem::take(&mut self.events);
        for ev in &events {
            match ev {
                Event::PointerButton {
                    pos,
                    button,
                    pressed: true,
                    modifiers,
                } => self.press(*pos, *button, *modifiers, time, layer),
                Event::PointerButton {
                    pos,
                    button,
                    pressed: false,
                    modifiers,
                } => self.release(*pos, *button, *modifiers),
                Event::MiddleClickPaste { pos, text } => {
                    self.middle_paste(*pos, text, mods, layer);
                }
                Event::PointerMoved(pos) => self.moved(*pos, mods),
                Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                } => {
                    if let Some(pos) = hover {
                        self.wheel(pos, *unit, *delta, *modifiers, layer);
                    }
                }
                _ => {}
            }
        }
        self.events = events;
        self.resize_cursor(hover, layer);
    }

    fn on_panes(&self, pos: Pos2, layer: LayerId) -> bool {
        self.ctx.layer_id_at(pos) == Some(layer)
    }

    /// The topmost pane whose whole rect contains `pos` (the scratch
    /// terminal, if shown there): its terminal, grid rect and outer rect.
    pub(super) fn top_pane(&self, pos: Pos2) -> Option<&(TerminalId, egui::Rect, egui::Rect)> {
        self.geom
            .panes
            .iter()
            .rev()
            .find(|(_, _, outer)| outer.contains(pos))
    }

    /// The topmost pane under `pos`: its terminal and grid rect.
    fn pane_at(&self, pos: Pos2) -> Option<(TerminalId, egui::Rect)> {
        self.top_pane(pos).map(|&(t, inner, _)| (t, inner))
    }

    fn inner_of(&self, term: TerminalId) -> Option<egui::Rect> {
        self.geom
            .panes
            .iter()
            .find(|(t, _, _)| *t == term)
            .map(|(_, inner, _)| *inner)
    }

    /// The separator under `pos`; none under the scratch terminal.
    fn separator_at(&self, pos: Pos2) -> Option<Separator> {
        if self.geom.scratch.is_some_and(|r| r.contains(pos)) {
            return None;
        }
        self.geom.seps.iter().copied().find(|s| {
            let g = s.grab;
            pos.x >= g.x && pos.x <= g.x + g.w && pos.y >= g.y && pos.y <= g.y + g.h
        })
    }

    /// The cell of `term` under `pos` (clamped to its grid).
    fn cell(&self, term: TerminalId, pos: Pos2) -> Option<(u16, u16)> {
        let inner = self.inner_of(term)?;
        let v = self.terms.get(&term)?;
        let rel = (
            (pos.x - inner.left()) * self.ppp,
            (pos.y - inner.top()) * self.ppp,
        );
        Some(cell_at(rel, self.cell_px, v.grid.cols, v.grid.rows))
    }

    /// The position of the cell (`col`, `row`) of `term`.
    fn pos_of(&self, term: TerminalId, cell: (u16, u16)) -> Option<Pos> {
        self.terms.get(&term)?.pos_at(cell.1, cell.0)
    }

    fn reporting(&self, term: TerminalId, mods: Modifiers) -> bool {
        !mods.shift
            && self
                .terms
                .get(&term)
                .is_some_and(|v| v.modes.mouse != MouseMode::Off)
    }

    fn report(
        &self,
        term: TerminalId,
        kind: MouseKind,
        button: u8,
        cell: (u16, u16),
        mods: Modifiers,
    ) {
        let mut event = MouseEvent::default();
        event.kind = kind;
        event.button = button;
        event.col = cell.0;
        event.row = cell.1;
        event.mods = mouse_mods(mods);
        self.send(ClientMsg::Mouse { term, event });
    }

    fn press(
        &mut self,
        pos: Pos2,
        button: PointerButton,
        mods: Modifiers,
        time: f64,
        layer: LayerId,
    ) {
        if !self.on_panes(pos, layer) {
            return;
        }
        if button == PointerButton::Primary && self.start_edge_drag(pos) {
            return;
        }
        if button == PointerButton::Primary && self.start_panel_drag(pos) {
            return;
        }
        if button == PointerButton::Primary
            && let Some(sep) = self.separator_at(pos)
            && let Some(tab) = self.active_tab_id()
        {
            self.sep_drag = Some(SepDrag {
                sep,
                tab,
                ratio: None,
            });
            return;
        }
        if button == PointerButton::Primary && self.press_lane(pos) {
            return;
        }
        let Some((term, _)) = self.pane_at(pos) else {
            return;
        };
        self.end_select_mode_on_press();
        self.click_focus(term);
        let Some(btn) = button_number(button) else {
            return;
        };
        let Some(cell) = self.cell(term, pos) else {
            return;
        };
        if self.reporting(term, mods) {
            self.report(term, MouseKind::Press, btn, cell, mods);
            self.reported = Some(ReportedPress { term, button: btn });
            self.last_report_cell = Some(cell);
            return;
        }
        if button != PointerButton::Primary {
            return; // right-click opens the pane menu (see `view`)
        }
        let Some(at) = self.pos_of(term, cell) else {
            return;
        };
        let mut sel = Selection::new(term, at);
        self.pending_span = None;
        match self.clicks.press(time, at) {
            2 => {
                sel.kind = SelKind::Word;
                self.request_span(term, at);
            }
            3 => sel.kind = SelKind::Line,
            _ => {}
        }
        self.selection = Some(sel);
        self.sel_drag = Some(term);
    }

    fn release(&mut self, pos: Pos2, button: PointerButton, mods: Modifiers) {
        if button == PointerButton::Primary {
            self.end_drags();
        }
        if let Some(r) = self.reported
            && button_number(button) == Some(r.button)
        {
            self.reported = None;
            if let Some(cell) = self.cell(r.term, pos) {
                self.report(r.term, MouseKind::Release, r.button, cell, mods);
            }
        }
        if button == PointerButton::Primary && self.sel_drag.take().is_some() {
            match self.selection.clone() {
                Some(sel) if sel.is_empty() => self.selection = None,
                // The word span is not here yet; its answer offers the text.
                Some(_) if self.pending_span.is_some() => {}
                // The selection settled: offer it as PRIMARY.
                Some(sel) => self.request_text(&sel, CopyTarget::Primary),
                None => {}
            }
        }
    }

    /// Pastes PRIMARY into the pane under `pos`, unless its program asked
    /// for mouse reports (Shift forces it).
    fn middle_paste(&mut self, pos: Pos2, text: &str, mods: Modifiers, layer: LayerId) {
        if !self.on_panes(pos, layer) {
            return;
        }
        let Some((term, _)) = self.pane_at(pos) else {
            return;
        };
        let reporting = self.reporting(term, Modifiers::NONE);
        if middle_paste_target(reporting, mods.shift) {
            self.paste_to(term, text);
        }
    }

    fn moved(&mut self, pos: Pos2, keymods: Modifiers) {
        if self.drag_edge(pos) || self.drag_panel(pos) || self.drag_scroll(pos) {
            return;
        }
        if let Some(drag) = &mut self.sep_drag {
            let sep = drag.sep;
            let ratio = drag_ratio(&sep, (pos.x, pos.y));
            drag.ratio = Some(ratio);
            self.set_ratio(&sep, ratio);
            return;
        }
        if let Some(term) = self.sel_drag {
            if let Some(cell) = self.cell(term, pos) {
                let head = self.pos_of(term, cell);
                if let (Some(sel), Some(head)) = (&mut self.selection, head) {
                    sel.head = head;
                }
            }
            return;
        }
        let target = match self.reported {
            Some(r) => Some((r.term, r.button)),
            None => self.pane_at(pos).map(|(t, _)| (t, NO_BUTTON)),
        };
        let Some((term, button)) = target else { return };
        let mode = self.terms.get(&term).map(|v| v.modes.mouse);
        let wanted = match mode {
            Some(MouseMode::Drag) => button != NO_BUTTON,
            Some(MouseMode::Motion) => true,
            _ => false,
        };
        if !wanted || (self.reported.is_none() && keymods.shift) {
            return;
        }
        if let Some(cell) = self.cell(term, pos)
            && self.last_report_cell != Some(cell)
        {
            self.last_report_cell = Some(cell);
            self.report(term, MouseKind::Move, button, cell, keymods);
        }
    }

    fn wheel(
        &mut self,
        pos: Pos2,
        unit: MouseWheelUnit,
        delta: Vec2,
        keymods: Modifiers,
        layer: LayerId,
    ) {
        if !self.on_panes(pos, layer) {
            return;
        }
        let Some((term, _)) = self.pane_at(pos) else {
            return;
        };
        let Some(v) = self.terms.get(&term) else {
            return;
        };
        let modes = v.modes;
        let cell_h_points = (self.cell_px.1 / self.ppp).max(1.0);
        let notches = match unit {
            MouseWheelUnit::Line => delta.y,
            MouseWheelUnit::Page => delta.y * f32::from(v.grid.rows.max(1)),
            MouseWheelUnit::Point => delta.y / cell_h_points,
        };
        let n = self.wheel.add(notches);
        match wheel_action(&modes, keymods.shift, n) {
            Some(WheelAction::Report { up, count }) => {
                self.report_wheel(term, pos, up, count.min(100), keymods);
            }
            Some(WheelAction::AlternateScroll { up, count }) => {
                self.report_wheel(term, pos, up, count.min(300), keymods);
            }
            Some(WheelAction::Scroll(delta)) => {
                self.scroll(term, Some(delta));
                self.select_mode_wheel(term);
            }
            None => {}
        }
    }

    /// Sends `count` wheel steps at the pointer's cell; the engine decides
    /// what the program receives.
    fn report_wheel(&self, term: TerminalId, pos: Pos2, up: bool, count: u32, mods: Modifiers) {
        let Some(cell) = self.cell(term, pos) else {
            return;
        };
        let kind = if up {
            MouseKind::WheelUp
        } else {
            MouseKind::WheelDown
        };
        for _ in 0..count {
            self.report(term, kind, 0, cell, mods);
        }
    }

    pub(super) fn active_tab_id(&self) -> Option<TabId> {
        let ws = self.ws.as_ref()?;
        let i = usize::try_from(ws.active_tab).ok()?;
        ws.tabs.get(i).map(|t| t.id)
    }

    /// Ends every drag a primary release ends: separator, scratch edge,
    /// panel edge and scrollbar thumb.
    pub(super) fn end_drags(&mut self) {
        self.end_sep_drag();
        self.end_edge_drag();
        self.end_panel_drag();
        self.scroll_drag = None;
    }

    /// Ends a separator drag; if it moved, tells the server the final ratio
    /// (one `SetRatio` per drag). The local override stays until the
    /// server's view carries it.
    fn end_sep_drag(&mut self) {
        if let Some(SepDrag {
            sep,
            tab,
            ratio: Some(ratio),
        }) = self.sep_drag.take()
        {
            self.send_ratio(tab, &sep, ratio);
        }
    }

    fn send_ratio(&self, tab: TabId, sep: &Separator, ratio: f32) {
        self.send(ClientMsg::SetRatio {
            tab,
            a: sep.a,
            b: sep.b,
            ratio,
        });
    }

    /// Records a dragged ratio and applies it to the active tab right away.
    fn set_ratio(&mut self, sep: &Separator, ratio: f32) {
        self.ratios.set(sep, ratio);
        if let Some(ws) = &mut self.ws {
            let active = usize::try_from(ws.active_tab).unwrap_or(usize::MAX);
            if let Some(tab) = ws.tabs.get_mut(active)
                && let Some(LayoutNode::Split { ratio: r, .. }) = tab.layout.nodes.get_mut(sep.node)
            {
                *r = ratio;
            }
        }
        self.refresh_active_layout();
    }

    /// Applies a ratio to the active tab and tells the server at once (a
    /// keyboard step, unlike a drag, is complete on its own).
    pub(super) fn commit_ratio(&mut self, sep: &Separator, ratio: f32) {
        self.set_ratio(sep, ratio);
        if let Some(tab) = self.active_tab_id() {
            self.send_ratio(tab, sep, ratio);
        }
    }

    /// Whether `pos` is on an open activity panel's drag handle.
    fn on_panel_edge(&self, pos: Pos2) -> bool {
        if self.geom.scratch.is_some_and(|r| r.contains(pos)) {
            return false;
        }
        let side = self.settings.activity_panel.side;
        self.geom
            .panels
            .iter()
            .any(|(_, rect)| panel_edge(*rect, side).contains(pos))
    }

    /// Starts dragging the activity panel edge under `pos`, if any.
    fn start_panel_drag(&mut self, pos: Pos2) -> bool {
        if self.geom.scratch.is_some_and(|r| r.contains(pos)) {
            return false;
        }
        let side = self.settings.activity_panel.side;
        let Some(term) = self
            .geom
            .panels
            .iter()
            .find(|(_, rect)| panel_edge(*rect, side).contains(pos))
            .map(|(t, _)| *t)
        else {
            return false;
        };
        self.panel_drag = Some(PanelDrag {
            term,
            start: self.settings.activity_panel.width_px,
        });
        true
    }

    /// Follows a panel drag: the width changes live, the layout with it.
    /// Returns whether a drag is in progress.
    fn drag_panel(&mut self, pos: Pos2) -> bool {
        let Some(drag) = self.panel_drag else {
            return false;
        };
        let outer = self
            .geom
            .panes
            .iter()
            .find(|(t, _, _)| *t == drag.term)
            .map(|(_, _, outer)| *outer);
        let panel = self
            .geom
            .panels
            .iter()
            .find(|(t, _)| *t == drag.term)
            .map(|(_, rect)| *rect);
        let (Some(outer), Some(panel)) = (outer, panel) else {
            // The terminal or its panel left the layout: the drag is over.
            self.end_panel_drag();
            return false;
        };
        let ap = &mut self.settings.activity_panel;
        let width = panel_width_at(
            outer.union(panel),
            ap.side,
            pos.x,
            min_grid_width(self.cell_px.0, self.ppp),
            ap.width_px,
        );
        if (width - ap.width_px).abs() > f32::EPSILON {
            ap.width_px = width;
            self.geom.valid = false;
        }
        true
    }

    /// Ends a panel drag; if the width changed, saves it (once per drag).
    fn end_panel_drag(&mut self) {
        if let Some(drag) = self.panel_drag.take() {
            let width = self.settings.activity_panel.width_px;
            if (width - drag.start).abs() > f32::EPSILON {
                self.save_setting(SettingChange::ActivityPanelWidth(width));
            }
        }
    }

    /// The resize cursor over (or while dragging) a separator or the scratch
    /// terminal's bottom edge.
    fn resize_cursor(&self, hover: Option<Pos2>, layer: LayerId) {
        let hover = hover.filter(|p| self.on_panes(*p, layer));
        if self.scratch.edge_drag.is_some() || hover.is_some_and(|p| self.on_scratch_edge(p)) {
            self.ctx.set_cursor_icon(CursorIcon::ResizeVertical);
            return;
        }
        if self.panel_drag.is_some() || hover.is_some_and(|p| self.on_panel_edge(p)) {
            self.ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
            return;
        }
        let sep = self
            .sep_drag
            .map(|d| d.sep)
            .or_else(|| hover.and_then(|p| self.separator_at(p)));
        if let Some(sep) = sep {
            self.ctx.set_cursor_icon(match sep.dir {
                jetty_core::SplitDir::Right => CursorIcon::ResizeHorizontal,
                jetty_core::SplitDir::Down => CursorIcon::ResizeVertical,
            });
        }
    }
}

/// Mouse report button numbers: 0 left, 1 middle, 2 right.
fn button_number(b: PointerButton) -> Option<u8> {
    match b {
        PointerButton::Primary => Some(0),
        PointerButton::Middle => Some(1),
        PointerButton::Secondary => Some(2),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use egui::{Rect, pos2};
    use jetty_config::SettingChange;
    use jetty_protocol::{
        ClientMsg, LayoutNode, MouseKind, MouseMode, OverviewRequest, SplitDir, TabView,
        TerminalId, WorkspaceView,
    };

    use super::super::test_support::{split, term, term_view, with_scratch};
    use super::super::view::pane_lane;
    use super::super::{ClientApp, Dialog};
    use crate::overview::overlay::OverviewState;
    use crate::panes::panel_edge;
    use crate::scrollbar::{Scrollback, target_offset, thumb};

    /// Terminal 1 above terminal 2, with terminal 1's activity panel open (on
    /// the default right side). Neither scrolls back nor reports the mouse.
    fn stacked_with_panel() -> ClientApp {
        let mut app = ClientApp::for_test();
        app.show(split(SplitDir::Down, term(1), term(2)));
        app.add_term(term(1), term_view(80, 24, 0, 0));
        app.add_term(term(2), term_view(80, 24, 0, 0));
        app.open_panel(term(1));
        app
    }

    /// The first separator's grab band.
    fn grab(app: &ClientApp) -> Rect {
        let g = app.geom.seps[0].grab;
        Rect::from_min_size(pos2(g.x, g.y), egui::vec2(g.w, g.h))
    }

    /// `term`'s panel drag handle.
    fn edge(app: &ClientApp, term: TerminalId) -> Rect {
        panel_edge(app.panel_rect(term), app.settings.activity_panel.side)
    }

    /// `term`'s scrollbar lane.
    fn lane(app: &ClientApp, term: TerminalId) -> Rect {
        let (inner, outer) = app.pane_rects(term);
        pane_lane(inner, outer).expect("a lane")
    }

    /// What `term`'s bar shows as its screen is now.
    fn scrollback_of(app: &ClientApp, term: TerminalId) -> Scrollback {
        let v = &app.terms[&term];
        Scrollback {
            rows: v.grid.rows,
            history: v.history,
            offset: v.display_offset,
        }
    }

    /// `term`'s thumb as its screen is now.
    fn thumb_of(app: &ClientApp, term: TerminalId) -> Rect {
        thumb(lane(app, term), &scrollback_of(app, term)).expect("a thumb")
    }

    /// The offset a drag of `term`'s thumb, grabbed at its middle, asks for
    /// with the pointer at `y`, as `term`'s screen is now.
    fn drag_target(app: &ClientApp, term: TerminalId, y: f32) -> u32 {
        let grab_dy = thumb_of(app, term).height() / 2.0;
        target_offset(lane(app, term), &scrollback_of(app, term), grab_dy, y)
    }

    fn scroll_to_offset(offset: u32) -> ClientMsg {
        ClientMsg::ScrollToOffset {
            term: term(1),
            offset,
        }
    }

    fn is_mouse_press(m: &ClientMsg, to: TerminalId) -> bool {
        matches!(m, ClientMsg::Mouse { term, event } if *term == to && event.kind == MouseKind::Press)
    }

    #[test]
    fn panel_edge_press_beats_the_separator_beside_it() {
        let mut app = stacked_with_panel();
        let sep = grab(&app);
        // The bottom of the panel's edge, inside the separator's grab band.
        let p = pos2(edge(&app, term(1)).center().x, sep.center().y - 1.0);
        assert!(edge(&app, term(1)).contains(p) && sep.contains(p));
        app.press_at(p);
        assert_eq!(app.panel_drag.map(|d| d.term), Some(term(1)));
        assert!(app.sep_drag.is_none(), "the separator took the press");
    }

    #[test]
    fn separator_press_beats_the_pane() {
        let mut app = stacked_with_panel();
        let sep = grab(&app);
        let p = pos2(400.0, sep.center().y - 1.0);
        assert!(app.pane_at(p).is_some());
        app.press_at(p);
        assert!(app.sep_drag.is_some());
        assert!(app.selection.is_none());
        assert_eq!(app.take_sent(), []);
    }

    #[test]
    fn lane_press_beats_the_pane() {
        let mut app = stacked_with_panel();
        let mut v = term_view(80, 24, 100, 0);
        v.modes.mouse = MouseMode::Click;
        app.add_term(term(1), v);
        let lane = lane(&app, term(1));
        let thumb = thumb_of(&app, term(1));
        // Above the thumb: a page up, not a mouse report.
        app.press_at(pos2(lane.center().x, lane.top() + 2.0));
        assert_eq!(
            app.take_sent(),
            vec![
                ClientMsg::Focus { term: term(1) },
                ClientMsg::Scroll {
                    term: term(1),
                    delta: 24
                },
            ]
        );
        app.release_at(pos2(lane.center().x, lane.top() + 2.0));
        assert_eq!(app.take_sent(), []);
        // On the thumb: a drag, still no report and no selection.
        app.press_at(thumb.center());
        assert_eq!(app.scroll_drag.map(|d| d.term), Some(term(1)));
        assert_eq!(app.take_sent(), []);
        assert!(app.selection.is_none() && app.reported.is_none());
    }

    #[test]
    fn scratch_edge_beats_a_panel_edge_under_it() {
        let mut app = stacked_with_panel();
        app.show(with_scratch(
            split(SplitDir::Down, term(1), term(2)),
            term(9),
        ));
        app.add_term(term(9), term_view(80, 10, 0, 0));
        let scratch = app.geom.scratch.expect("the scratch terminal is shown");
        let p = pos2(edge(&app, term(1)).center().x, scratch.bottom() - 1.0);
        assert!(edge(&app, term(1)).contains(p));
        app.press_at(p);
        assert!(app.scratch.edge_drag.is_some());
        assert!(app.panel_drag.is_none());
    }

    #[test]
    fn panel_edge_press_inside_the_scratch_terminal_goes_to_the_scratch_terminal() {
        let mut app = stacked_with_panel();
        app.show(with_scratch(
            split(SplitDir::Down, term(1), term(2)),
            term(9),
        ));
        app.add_term(term(9), term_view(80, 10, 0, 0));
        let scratch = app.geom.scratch.expect("the scratch terminal is shown");
        let p = pos2(edge(&app, term(1)).center().x, scratch.center().y);
        assert!(edge(&app, term(1)).contains(p));
        app.press_at(p);
        assert!(app.panel_drag.is_none(), "a panel drag started");
        assert!(
            app.scratch.focus,
            "the scratch terminal did not get the keys"
        );
        assert_eq!(app.sel_drag, Some(term(9)));
        assert_eq!(app.selection.as_ref().map(|s| s.term), Some(term(9)));
    }

    #[test]
    fn lane_press_without_scrollback_reaches_the_program() {
        let mut app = stacked_with_panel();
        let p = lane(&app, term(1)).center();
        // No reporting: a selection starts.
        app.press_at(p);
        assert_eq!(app.sel_drag, Some(term(1)));
        app.release_at(p);
        // Reporting: the program gets the press.
        let mut v = term_view(80, 24, 0, 0);
        v.modes.mouse = MouseMode::Click;
        app.add_term(term(1), v);
        app.take_sent();
        app.press_at(p);
        let sent = app.take_sent();
        assert!(sent.iter().any(|m| is_mouse_press(m, term(1))), "{sent:?}");
        assert!(app.scroll_drag.is_none());
    }

    #[test]
    fn a_middle_press_on_the_lane_is_not_swallowed() {
        let mut app = stacked_with_panel();
        let mut v = term_view(80, 24, 100, 0);
        v.modes.mouse = MouseMode::Click;
        app.add_term(term(1), v);
        app.take_sent();
        app.press_button(lane(&app, term(1)).center(), egui::PointerButton::Middle);
        let sent = app.take_sent();
        assert!(sent.iter().any(|m| is_mouse_press(m, term(1))), "{sent:?}");
        assert!(app.scroll_drag.is_none());
    }

    #[test]
    fn lane_press_on_the_alternate_screen_reaches_the_program() {
        let mut app = stacked_with_panel();
        let mut v = term_view(80, 24, 100, 0);
        v.modes.alt_screen = true;
        v.modes.mouse = MouseMode::Click;
        app.add_term(term(1), v);
        app.press_at(lane(&app, term(1)).center());
        let sent = app.take_sent();
        assert!(sent.iter().any(|m| is_mouse_press(m, term(1))), "{sent:?}");
        assert!(!sent.iter().any(|m| matches!(m, ClientMsg::Scroll { .. })));
        assert!(app.scroll_drag.is_none());
    }

    #[test]
    fn panel_drag_saves_its_width_once_on_release() {
        let mut app = stacked_with_panel();
        let e = edge(&app, term(1));
        app.press_at(e.center());
        app.move_to(pos2(700.0, e.center().y));
        app.move_to(pos2(650.0, e.center().y));
        assert_eq!(app.settings.activity_panel.width_px, 550.0);
        assert_eq!(app.take_saved(), [], "saved during the drag");
        app.release_at(pos2(650.0, e.center().y));
        assert!(app.panel_drag.is_none());
        assert_eq!(
            app.take_saved(),
            vec![SettingChange::ActivityPanelWidth(550.0)]
        );
        // Over: moving changes nothing more.
        app.move_to(pos2(500.0, e.center().y));
        assert_eq!(app.settings.activity_panel.width_px, 550.0);
        assert_eq!(app.take_saved(), []);
    }

    #[test]
    fn panel_drag_back_to_its_start_saves_nothing() {
        let mut app = stacked_with_panel();
        let e = edge(&app, term(1));
        app.press_at(e.center());
        app.release_at(e.center());
        assert!(app.panel_drag.is_none());
        app.press_at(e.center());
        app.move_to(pos2(700.0, e.center().y));
        app.move_to(e.center());
        app.release_at(e.center());
        assert_eq!(app.take_saved(), []);
    }

    #[test]
    fn scroll_drag_ends_on_release() {
        let mut app = stacked_with_panel();
        app.add_term(term(1), term_view(80, 24, 100, 0));
        let t = thumb_of(&app, term(1));
        app.press_at(t.center());
        app.take_sent();
        let up = t.center() - egui::vec2(0.0, 100.0);
        let target = drag_target(&app, term(1), up.y);
        assert!(target > 0, "{target}");
        app.move_to(up);
        assert_eq!(app.take_sent(), vec![scroll_to_offset(target)]);
        app.release_at(t.center());
        assert!(app.scroll_drag.is_none());
        app.move_to(t.center() - egui::vec2(0.0, 200.0));
        assert_eq!(app.take_sent(), []);
    }

    /// Starts each drag with its own press, then `open` (a dialog or the
    /// Overview) shows: the next frame's `pointer` ends the drag, a changed
    /// panel width is saved once, and after `close` moving drags nothing.
    fn drags_end_when(open: fn(&mut ClientApp), close: fn(&mut ClientApp)) {
        let mut app = stacked_with_panel();
        app.add_term(term(1), term_view(80, 24, 100, 0));
        let e = edge(&app, term(1));
        app.press_at(e.center());
        app.move_to(pos2(650.0, e.center().y));
        open(&mut app);
        app.feed(Vec::new());
        assert!(app.panel_drag.is_none(), "the panel drag goes on");
        assert_eq!(
            app.take_saved(),
            vec![SettingChange::ActivityPanelWidth(550.0)]
        );
        close(&mut app);
        let t = thumb_of(&app, term(1));
        app.press_at(t.center());
        assert!(app.scroll_drag.is_some());
        app.take_sent();
        open(&mut app);
        app.feed(Vec::new());
        assert!(app.scroll_drag.is_none(), "the thumb drag goes on");
        close(&mut app);
        app.move_to(t.center() - egui::vec2(0.0, 100.0));
        assert_eq!(app.take_sent(), []);
        assert_eq!(app.settings.activity_panel.width_px, 550.0);
        assert_eq!(app.take_saved(), []);
    }

    /// `ws` with a second tab, the active one, showing only terminal 3.
    fn on_other_tab(mut ws: WorkspaceView) -> WorkspaceView {
        let mut tab = TabView::default();
        tab.layout.nodes = vec![LayoutNode::Leaf(term(3))];
        tab.focused = term(3);
        ws.tabs.push(tab);
        ws.active_tab = 1;
        ws
    }

    /// Terminal 2 reports mouse motion: a move over it is sent when nothing
    /// swallows it.
    fn terminal_2_reports(app: &mut ClientApp) {
        for n in [2, 3] {
            let mut v = term_view(80, 24, 0, 0);
            v.modes.mouse = MouseMode::Motion;
            app.add_term(term(n), v);
        }
    }

    fn is_mouse_move(m: &ClientMsg, to: TerminalId) -> bool {
        matches!(m, ClientMsg::Mouse { term, event } if *term == to && event.kind == MouseKind::Move)
    }

    /// A panel drag whose terminal leaves the layout (closed, or another tab
    /// shown) ends at the next move, which routes normally, and saves the
    /// changed width once.
    fn panel_drag_loses_its_terminal(leave: fn(&mut ClientApp) -> TerminalId) {
        let mut app = stacked_with_panel();
        terminal_2_reports(&mut app);
        let e = edge(&app, term(1));
        app.press_at(e.center());
        app.move_to(pos2(650.0, e.center().y));
        assert_eq!(app.take_saved(), []);
        let shown = leave(&mut app);
        let over_2 = app.pane_rects(shown).0.center();
        app.take_sent();
        app.move_to(over_2);
        assert!(app.panel_drag.is_none(), "the panel drag goes on");
        let sent = app.take_sent();
        assert!(sent.iter().any(|m| is_mouse_move(m, shown)), "{sent:?}");
        assert_eq!(
            app.take_saved(),
            vec![SettingChange::ActivityPanelWidth(550.0)]
        );
        app.release_at(over_2);
        assert_eq!(app.take_saved(), [], "saved twice");
    }

    #[test]
    fn panel_drag_ends_when_its_terminal_closes() {
        panel_drag_loses_its_terminal(|app| {
            // Terminal 1 closed: terminal 2 alone.
            let mut ws = WorkspaceView::default();
            let mut tab = TabView::default();
            tab.layout.nodes = vec![LayoutNode::Leaf(term(2))];
            tab.focused = term(2);
            ws.tabs.push(tab);
            app.show(ws);
            term(2)
        });
    }

    #[test]
    fn panel_drag_ends_when_the_tab_changes() {
        panel_drag_loses_its_terminal(|app| {
            let ws = on_other_tab(app.ws.clone().expect("a workspace"));
            app.show(ws);
            term(3)
        });
    }

    /// A thumb drag whose terminal leaves the layout ends at the next move.
    fn thumb_drag_loses_its_terminal(leave: fn(&mut ClientApp) -> TerminalId) {
        let mut app = stacked_with_panel();
        terminal_2_reports(&mut app);
        app.add_term(term(1), term_view(80, 24, 100, 0));
        let t = thumb_of(&app, term(1));
        app.press_at(t.center());
        assert!(app.scroll_drag.is_some());
        let shown = leave(&mut app);
        let over_2 = app.pane_rects(shown).0.center();
        app.take_sent();
        app.move_to(over_2);
        assert!(app.scroll_drag.is_none(), "the thumb drag goes on");
        let sent = app.take_sent();
        assert!(sent.iter().any(|m| is_mouse_move(m, shown)), "{sent:?}");
    }

    #[test]
    fn thumb_drag_ends_when_its_terminal_closes() {
        thumb_drag_loses_its_terminal(|app| {
            let mut ws = WorkspaceView::default();
            let mut tab = TabView::default();
            tab.layout.nodes = vec![LayoutNode::Leaf(term(2))];
            tab.focused = term(2);
            ws.tabs.push(tab);
            app.show(ws);
            term(2)
        });
    }

    #[test]
    fn thumb_drag_ends_when_the_tab_changes() {
        thumb_drag_loses_its_terminal(|app| {
            let ws = on_other_tab(app.ws.clone().expect("a workspace"));
            app.show(ws);
            term(3)
        });
    }

    #[test]
    fn a_lost_release_ends_the_separator_drag_like_its_release() {
        let mut app = stacked_with_panel();
        let g = grab(&app);
        app.press_at(g.center());
        app.move_to(g.center() + egui::vec2(0.0, 40.0));
        assert_eq!(app.take_sent(), []);
        app.lose_release(g.center());
        app.feed(Vec::new());
        assert!(app.sep_drag.is_none(), "the separator drag goes on");
        let sent = app.take_sent();
        assert!(
            matches!(sent.as_slice(), [ClientMsg::SetRatio { .. }]),
            "{sent:?}"
        );
        app.move_to(g.center() + egui::vec2(0.0, 80.0));
        assert_eq!(app.take_sent(), []);
    }

    #[test]
    fn a_lost_release_ends_the_scratch_edge_drag() {
        let mut app = stacked_with_panel();
        app.show(with_scratch(
            split(SplitDir::Down, term(1), term(2)),
            term(9),
        ));
        app.add_term(term(9), term_view(80, 10, 0, 0));
        let scratch = app.geom.scratch.expect("the scratch terminal is shown");
        let p = pos2(10.0, scratch.bottom() - 1.0);
        app.press_at(p);
        assert!(app.scratch.edge_drag.is_some());
        app.lose_release(p);
        app.feed(Vec::new());
        assert!(app.scratch.edge_drag.is_none(), "the edge drag goes on");
    }

    #[test]
    fn a_lost_release_ends_the_panel_drag_and_saves_once() {
        let mut app = stacked_with_panel();
        let e = edge(&app, term(1));
        app.press_at(e.center());
        app.move_to(pos2(650.0, e.center().y));
        app.lose_release(pos2(650.0, e.center().y));
        // The frame that delivers the late release also saves once.
        app.feed(Vec::new());
        assert!(app.panel_drag.is_none(), "the panel drag goes on");
        assert_eq!(
            app.take_saved(),
            vec![SettingChange::ActivityPanelWidth(550.0)]
        );
        app.release_at(pos2(650.0, e.center().y));
        app.move_to(pos2(500.0, e.center().y));
        assert_eq!(app.settings.activity_panel.width_px, 550.0);
        assert_eq!(app.take_saved(), [], "saved twice");
    }

    #[test]
    fn a_lost_release_ends_the_thumb_drag() {
        let mut app = stacked_with_panel();
        app.add_term(term(1), term_view(80, 24, 100, 0));
        let t = thumb_of(&app, term(1));
        app.press_at(t.center());
        app.lose_release(t.center());
        app.feed(Vec::new());
        assert!(app.scroll_drag.is_none(), "the thumb drag goes on");
        app.take_sent();
        app.move_to(t.center() - egui::vec2(0.0, 100.0));
        assert_eq!(app.take_sent(), []);
    }

    #[test]
    fn a_release_in_the_frame_egui_sees_it_saves_once() {
        let mut app = stacked_with_panel();
        let e = edge(&app, term(1));
        app.press_at(e.center());
        app.move_to(pos2(650.0, e.center().y));
        app.release_at(pos2(650.0, e.center().y));
        assert_eq!(
            app.take_saved(),
            vec![SettingChange::ActivityPanelWidth(550.0)]
        );
    }

    #[test]
    fn losing_focus_ends_a_panel_drag_and_saves_once() {
        let mut app = stacked_with_panel();
        terminal_2_reports(&mut app);
        let e = edge(&app, term(1));
        app.press_at(e.center());
        app.move_to(pos2(650.0, e.center().y));
        assert_eq!(app.take_saved(), []);
        app.feed(vec![egui::Event::WindowFocused(false)]);
        assert!(app.panel_drag.is_none(), "the panel drag goes on");
        assert_eq!(
            app.take_saved(),
            vec![SettingChange::ActivityPanelWidth(550.0)]
        );
        app.take_sent();
        let over_2 = app.pane_rects(term(2)).0.center();
        app.move_to(over_2);
        let sent = app.take_sent();
        assert!(sent.iter().any(|m| is_mouse_move(m, term(2))), "{sent:?}");
        assert_eq!(app.take_saved(), [], "saved twice");
    }

    #[test]
    fn losing_focus_ends_a_thumb_drag() {
        let mut app = stacked_with_panel();
        terminal_2_reports(&mut app);
        app.add_term(term(1), term_view(80, 24, 100, 0));
        let t = thumb_of(&app, term(1));
        app.press_at(t.center());
        assert!(app.scroll_drag.is_some());
        app.feed(vec![egui::Event::WindowFocused(false)]);
        assert!(app.scroll_drag.is_none(), "the thumb drag goes on");
        app.take_sent();
        app.move_to(app.pane_rects(term(2)).0.center());
        let sent = app.take_sent();
        assert!(sent.iter().any(|m| is_mouse_move(m, term(2))), "{sent:?}");
    }

    /// One frame holding a primary release.
    fn release_event(pos: egui::Pos2) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn a_move_in_the_frame_of_the_release_still_drags_the_panel() {
        let mut app = stacked_with_panel();
        let e = edge(&app, term(1));
        app.press_at(e.center());
        app.move_to(pos2(650.0, e.center().y));
        let end = pos2(600.0, e.center().y);
        app.feed(vec![egui::Event::PointerMoved(end), release_event(end)]);
        assert_eq!(
            app.take_saved(),
            vec![SettingChange::ActivityPanelWidth(600.0)]
        );
    }

    #[test]
    fn a_move_in_the_frame_of_the_release_still_drags_the_separator() {
        let mut app = stacked_with_panel();
        let g = grab(&app);
        app.press_at(g.center());
        app.move_to(g.center() + egui::vec2(0.0, 20.0));
        let end = g.center() + egui::vec2(0.0, 40.0);
        app.feed(vec![egui::Event::PointerMoved(end), release_event(end)]);
        let sent = app.take_sent();
        let expected = crate::panes::drag_ratio(&app.geom.seps[0], (end.x, end.y));
        assert!(
            matches!(sent.as_slice(), [ClientMsg::SetRatio { ratio, .. }] if (*ratio - expected).abs() < 1e-4),
            "{sent:?} expected {expected}"
        );
    }

    #[test]
    fn a_move_in_the_frame_of_the_release_still_drags_the_thumb() {
        let mut app = stacked_with_panel();
        terminal_2_reports(&mut app);
        app.add_term(term(1), term_view(80, 24, 100, 0));
        let t = thumb_of(&app, term(1));
        app.press_at(t.center());
        app.take_sent();
        let end = t.center() - egui::vec2(0.0, 100.0);
        let target = drag_target(&app, term(1), end.y);
        assert!(target > 0, "{target}");
        app.feed(vec![egui::Event::PointerMoved(end), release_event(end)]);
        assert_eq!(app.take_sent(), vec![scroll_to_offset(target)]);
    }

    #[test]
    fn thumb_drag_sends_an_absolute_offset_only_when_it_changes() {
        let mut app = stacked_with_panel();
        app.add_term(term(1), term_view(80, 24, 100, 0));
        let t = thumb_of(&app, term(1));
        app.press_at(t.center());
        assert_eq!(
            app.take_sent(),
            vec![ClientMsg::Focus { term: term(1) }],
            "a press on the thumb focuses and scrolls nothing"
        );
        // A still pointer sends nothing.
        app.move_to(t.center());
        assert_eq!(app.take_sent(), []);
        let up = t.center() - egui::vec2(0.0, 100.0);
        let first = drag_target(&app, term(1), up.y);
        assert!(first > 0, "{first}");
        app.move_to(up);
        assert_eq!(app.take_sent(), vec![scroll_to_offset(first)]);
        // A sideways move keeps the target: nothing is sent.
        app.move_to(up + egui::vec2(3.0, 0.0));
        assert_eq!(app.take_sent(), []);
        // Output streams in: the server's view holds more history and has
        // anchored to its text, further back. The same pointer height asks
        // for its own absolute offset, not a step from the last one.
        if let Some(v) = app.terms.get_mut(&term(1)) {
            v.history = 400;
            v.display_offset = first + 300;
        }
        // The grab is where the press caught the thumb, before it shrank.
        let grab_dy = t.height() / 2.0;
        let streamed = target_offset(
            lane(&app, term(1)),
            &scrollback_of(&app, term(1)),
            grab_dy,
            up.y,
        );
        assert_ne!(streamed, first);
        app.move_to(up);
        assert_eq!(app.take_sent(), vec![scroll_to_offset(streamed)]);
        // Past the bottom: offset 0, the live screen.
        app.move_to(pos2(up.x, 5000.0));
        assert_eq!(app.take_sent(), vec![scroll_to_offset(0)]);
    }

    #[test]
    fn drags_end_when_a_dialog_opens() {
        drags_end_when(
            |app| app.dialog = Some(Dialog::About),
            |app| app.dialog = None,
        );
    }

    #[test]
    fn drags_end_when_the_overview_opens() {
        drags_end_when(
            |app| {
                let ov = OverviewState::new(OverviewRequest::Show, None, &app.bindings);
                app.overview = Some(ov);
            },
            |app| app.overview = None,
        );
    }

    #[test]
    fn a_thumb_drag_ends_when_its_bar_goes_away() {
        let mut app = stacked_with_panel();
        terminal_2_reports(&mut app);
        app.add_term(term(1), term_view(80, 24, 100, 0));
        let t = thumb_of(&app, term(1));
        app.press_at(t.center());
        assert!(app.scroll_drag.is_some());
        // The program enters the alternate screen and asks for mouse reports.
        if let Some(v) = app.terms.get_mut(&term(1)) {
            v.modes.alt_screen = true;
            v.modes.mouse = MouseMode::Click;
        }
        app.take_sent();
        let over_1 = app.pane_rects(term(1)).0.center();
        app.move_to(over_1);
        assert!(app.scroll_drag.is_none(), "the drag outlived its bar");
        let sent = app.take_sent();
        assert!(
            !sent
                .iter()
                .any(|m| matches!(m, ClientMsg::ScrollToOffset { .. })),
            "{sent:?}"
        );
        // History cleared mid-drag ends it too.
        app.add_term(term(1), term_view(80, 24, 100, 0));
        app.press_at(thumb_of(&app, term(1)).center());
        assert!(app.scroll_drag.is_some());
        if let Some(v) = app.terms.get_mut(&term(1)) {
            v.history = 0;
        }
        app.take_sent();
        app.move_to(over_1);
        assert!(app.scroll_drag.is_none(), "the drag outlived its history");
        assert_eq!(app.take_sent(), []);
    }

    #[test]
    fn a_middle_click_paste_on_the_lane_pastes() {
        let mut app = stacked_with_panel();
        app.add_term(term(1), term_view(80, 24, 100, 0));
        let p = lane(&app, term(1)).center();
        app.press_button(p, egui::PointerButton::Middle);
        app.feed(vec![egui::Event::MiddleClickPaste {
            pos: p,
            text: "hi".to_owned(),
        }]);
        let sent = app.take_sent();
        assert!(
            sent.contains(&ClientMsg::Paste {
                term: term(1),
                text: "hi".to_owned()
            }),
            "{sent:?}"
        );
    }

    #[test]
    fn two_presses_on_one_spot_are_two_single_clicks() {
        let mut app = stacked_with_panel();
        let p = app.pane_rects(term(1)).0.center();
        for _ in 0..2 {
            app.press_at(p);
            let kind = app.selection.as_ref().map(|s| s.kind);
            assert_eq!(kind, Some(crate::selection::SelKind::Cell));
            app.release_at(p);
        }
    }
}
