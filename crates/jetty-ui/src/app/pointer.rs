//! Mouse input over the panes: focus on click, selection (click, drag,
//! double-click word, triple-click line, Ctrl+Alt+drag block), mouse reporting to programs that
//! ask for it (Shift forces a selection instead), the wheel, and routing
//! presses and motion to the drags (separators and the activity panel's
//! edge in `drags`, the scratch terminal's bottom edge in `scratch`,
//! scrollbar thumbs: a press on a pane's scrollbar lane is the bar's, see
//! `scrollbar_view`), and the pointer's cell and Ctrl to the link under it
//! (`links`; hovering changes nothing a program is told). A Ctrl+click on an
//! armed link is Jetty's alone: it opens the link, and neither its press nor
//! its release reaches the program or starts a selection. The scratch
//! terminal, when shown, is the topmost pane.

use egui::{Event, LayerId, Modifiers, MouseWheelUnit, PointerButton, Pos2, Vec2};
use jetty_protocol::{ClientMsg, MouseEvent, MouseKind, MouseMode, Pos, TabId, TerminalId};

use super::{ClientApp, CopyTarget, ReportedPress, SepDrag};
use crate::input::egui_mod_bits;
use crate::input_router::{WheelAction, cell_at, middle_paste_target, press_kind, wheel_action};
use crate::panes::{Separator, drag_ratio};
use crate::selection::{SelKind, Selection};

/// Mouse report button for "no button held" on motion events.
const NO_BUTTON: u8 = 3;

/// The buttons whose presses are reported, at their report button numbers
/// (see [`button_number`]).
const REPORTED_BUTTONS: [PointerButton; 3] = [
    PointerButton::Primary,
    PointerButton::Middle,
    PointerButton::Secondary,
];

impl ClientApp {
    /// Handles this frame's pointer events. `layer` is the panes' layer; a
    /// press over anything drawn above it (a menu, a popup) is not ours.
    pub(super) fn pointer(&mut self, layer: LayerId) {
        let (time, mods, hover, primary_down, down) = self.ctx.input(|i| {
            (
                i.time,
                i.modifiers,
                i.pointer.hover_pos(),
                i.pointer.primary_down(),
                REPORTED_BUTTONS.map(|b| i.pointer.button_down(b)),
            )
        });
        let focus_lost = self
            .events
            .iter()
            .any(|e| matches!(e, Event::WindowFocused(false)));
        // The Overview covers the panes; the preview takes no mouse input.
        let covered = self.dialog.is_open() || self.overview.is_some();
        self.release_lost_presses(down, covered || focus_lost, mods);
        if covered {
            self.sel_drag = None;
            self.end_drags();
            self.drop_link_hover();
            return;
        }
        // A lost release or lost focus ends every drag as a release would.
        // A release in this pass is left to its event, in order after any
        // motion before it (egui already counts that button as up).
        let released = released_in(&self.events, PointerButton::Primary);
        if (!primary_down && !released) || focus_lost {
            self.end_drags();
            // A Ctrl+click whose release was lost: no later release is its.
            self.link_press = false;
        }
        // Pressing or releasing Ctrl with the pointer still arms or disarms the link under it.
        self.link_ctrl(mods.ctrl);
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
                } => self.release(*pos, *button, *modifiers, layer),
                Event::MiddleClickPaste { pos, text } => {
                    self.middle_paste(*pos, text, mods, layer);
                }
                Event::PointerMoved(pos) => self.moved(*pos, mods, layer),
                Event::PointerGone => self.drop_link_hover(),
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
        self.link_cursor();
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
    pub(super) fn cell(&self, term: TerminalId, pos: Pos2) -> Option<(u16, u16)> {
        let inner = self.inner_of(term)?;
        let v = self.terms.get(&term)?;
        let rel = (
            (pos.x - inner.left()) * self.ppp,
            (pos.y - inner.top()) * self.ppp,
        );
        Some(cell_at(rel, self.cell_px, v.grid.cols(), v.grid.rows()))
    }

    /// The position of the cell (`col`, `row`) of `term`.
    pub(super) fn pos_of(&self, term: TerminalId, cell: (u16, u16)) -> Option<Pos> {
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
        event.mods = egui_mod_bits(mods);
        self.send(ClientMsg::Mouse { term, event });
    }

    /// Releases each held press whose release will not reach
    /// [`Self::release`], at its last reported cell: every one when `all` (a
    /// dialog or the Overview covers the panes, or the window lost focus);
    /// one whose pane left the view (another tab shown, the scratch terminal
    /// hidden, the terminal closed); one whose button egui counts as up
    /// (`down`, by report button number) with no release in this pass: a
    /// lost release, delivered in a pass that did not run `pointer` (the
    /// window hidden, the panes not drawn).
    fn release_lost_presses(&mut self, down: [bool; 3], all: bool, mods: Modifiers) {
        for (i, button) in REPORTED_BUTTONS.into_iter().enumerate() {
            let Some(press) = self.reported[i] else {
                continue;
            };
            let lost = all
                || self.inner_of(press.term).is_none()
                || (!down[i] && !released_in(&self.events, button));
            if lost {
                self.release_reported(i, None, mods);
            }
        }
    }

    /// Reports the release of the press held for report button `i`, to the
    /// terminal that got the press: at the cell of that terminal under `pos`
    /// (clamped to its grid, whichever pane `pos` is over), else at the last
    /// cell reported for the press. A press whose terminal is gone from this
    /// window (closed, or moved to another window or workspace) is
    /// forgotten: the server releases a press whose terminal left the
    /// window's reach.
    fn release_reported(&mut self, i: usize, pos: Option<Pos2>, mods: Modifiers) {
        let Some(press) = self.reported.get_mut(i).and_then(Option::take) else {
            return;
        };
        if !self.terms.contains_key(&press.term) {
            return;
        }
        let cell = pos
            .and_then(|p| self.cell(press.term, p))
            .unwrap_or(press.cell);
        self.report(press.term, MouseKind::Release, press.button, cell, mods);
    }

    fn press(
        &mut self,
        pos: Pos2,
        button: PointerButton,
        mods: Modifiers,
        time: f64,
        layer: LayerId,
    ) {
        // A held button pressed again was released unseen: its press gets
        // its release first, so a button is never held twice.
        if let Some(btn) = button_number(button) {
            self.release_reported(usize::from(btn), None, mods);
        }
        if button == PointerButton::Primary {
            self.link_press = false;
        }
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
        // Ctrl+click on an armed link opens it; Shift keeps its selection meaning. As for any click
        // on a pane, select mode and a preedit end and the pane takes focus (above).
        if button == PointerButton::Primary
            && mods.ctrl
            && !mods.shift
            && let Some(hover) = self.armed_link_at(term, cell).cloned()
        {
            self.open_link(&hover);
            self.link_press = true;
            // It ends a click count, so the next click on this cell is a single click.
            self.clicks = crate::input_router::ClickCounter::default();
            return;
        }
        if self.reporting(term, mods) {
            self.report(term, MouseKind::Press, btn, cell, mods);
            if let Some(slot) = self.reported.get_mut(usize::from(btn)) {
                *slot = Some(ReportedPress {
                    term,
                    button: btn,
                    cell,
                });
            }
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
        sel.kind = press_kind(self.clicks.press(time, at), mods);
        if sel.kind == SelKind::Word {
            self.request_span(term, at);
        }
        self.selection = Some(sel);
        self.sel_drag = Some(term);
        self.drop_link_hover();
    }

    fn release(&mut self, pos: Pos2, button: PointerButton, mods: Modifiers, layer: LayerId) {
        // The release of a Ctrl+click that opened a link is Jetty's too.
        if button == PointerButton::Primary && std::mem::take(&mut self.link_press) {
            return;
        }
        if button == PointerButton::Primary {
            self.end_drags();
        }
        if let Some(btn) = button_number(button) {
            self.release_reported(usize::from(btn), Some(pos), mods);
        }
        if button == PointerButton::Primary && self.sel_drag.take().is_some() {
            match self.selection.clone() {
                // A click, no drag: its press dropped the link under the pointer, so ask again, and
                // a Ctrl+click without moving finds it armed.
                Some(sel) if sel.is_empty() => {
                    self.selection = None;
                    self.link_pointer_at(pos, layer);
                }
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

    fn moved(&mut self, pos: Pos2, keymods: Modifiers, layer: LayerId) {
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
                    sel.drag_to(head);
                }
            }
            return;
        }
        // With buttons held, motion goes to the lowest one's terminal.
        let held = self.reported.iter().flatten().next().copied();
        // A button held for the program is its drag: no link is asked about meanwhile. Either
        // way what the program is told below is as it was.
        if held.is_none() {
            self.link_pointer_at(pos, layer);
        }
        let target = match held {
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
        if !wanted || (held.is_none() && keymods.shift) {
            return;
        }
        let last = held.map_or(self.last_report_cell, |r| Some(r.cell));
        if let Some(cell) = self.cell(term, pos)
            && last != Some(cell)
        {
            self.last_report_cell = Some(cell);
            // The cell is reported to `term`: each press held there ends here.
            for r in self.reported.iter_mut().flatten() {
                if r.term == term {
                    r.cell = cell;
                }
            }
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

/// Whether `events` hold a release of `button`.
fn released_in(events: &[Event], button: PointerButton) -> bool {
    events.iter().any(|e| {
        matches!(
            e,
            Event::PointerButton { button: b, pressed: false, .. } if *b == button
        )
    })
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
