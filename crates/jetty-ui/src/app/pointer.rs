//! Mouse input over the panes: focus on click, selection (click, drag,
//! double-click word, triple-click line), mouse reporting to programs that
//! ask for it (Shift forces a selection instead), the wheel, and routing
//! presses and motion to the drags (separators and the activity panel's
//! edge in `drags`, the scratch terminal's bottom edge in `scratch`,
//! scrollbar thumbs: a press on a pane's scrollbar lane is the bar's, see
//! `scrollbar_view`). The scratch terminal, when shown, is the topmost pane.

use egui::{Event, LayerId, Modifiers, MouseWheelUnit, PointerButton, Pos2, Vec2};
use jetty_protocol::{ClientMsg, MouseEvent, MouseKind, MouseMode, Pos, TabId, TerminalId};

use super::{ClientApp, CopyTarget, ReportedPress, SepDrag};
use crate::input::mouse_mods;
use crate::input_router::{WheelAction, cell_at, middle_paste_target, wheel_action};
use crate::panes::{Separator, drag_ratio};
use crate::selection::{SelKind, Selection};

/// Mouse report button for "no button held" on motion events.
const NO_BUTTON: u8 = 3;

impl ClientApp {
    /// Handles this frame's pointer events. `layer` is the panes' layer; a
    /// press over anything drawn above it (a menu, a popup) is not ours.
    pub(super) fn pointer(&mut self, layer: LayerId) {
        // The Overview covers the panes; the preview takes no mouse input.
        if self.dialog.is_open() || self.overview.is_some() {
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

    pub(super) fn on_panes(&self, pos: Pos2, layer: LayerId) -> bool {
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
    pub(super) fn pane_at(&self, pos: Pos2) -> Option<(TerminalId, egui::Rect)> {
        self.top_pane(pos).map(|&(t, inner, _)| (t, inner))
    }

    /// `term`'s grid rect, if it has a pane (the scratch terminal included).
    pub(super) fn inner_of(&self, term: TerminalId) -> Option<egui::Rect> {
        self.geom
            .panes
            .iter()
            .find(|(t, _, _)| *t == term)
            .map(|(_, inner, _)| *inner)
    }

    /// The separator under `pos`; none under the scratch terminal.
    pub(super) fn separator_at(&self, pos: Pos2) -> Option<Separator> {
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
        Some(cell_at(rel, self.cell_px, v.grid.cols(), v.grid.rows()))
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
        self.ime_pointer_press();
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
        // The drag belongs to its tab: with another tab shown, or the tab
        // gone, it is over (its last ratio goes to its own tab) and this
        // move routes normally.
        if self
            .sep_drag
            .is_some_and(|d| self.active_tab_id() != Some(d.tab))
        {
            self.end_sep_drag();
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
            MouseWheelUnit::Page => delta.y * f32::from(v.grid.rows().max(1)),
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
