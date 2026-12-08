//! Mouse input over the panes: focus on click, selection (click, drag,
//! double-click word, triple-click line), mouse reporting to programs that
//! ask for it (Shift forces a selection instead), the wheel, and dragging
//! separators and the scratch terminal's bottom edge. The scratch terminal,
//! when shown, is the topmost pane.

use egui::{CursorIcon, Event, LayerId, Modifiers, MouseWheelUnit, PointerButton, Pos2, Vec2};
use jetty_protocol::{ClientMsg, LayoutNode, MouseEvent, MouseKind, MouseMode, TabId, TerminalId};

use super::{ClientApp, CopyTarget, ReportedPress, SepDrag};
use crate::input::key_to_bytes;
use crate::input_router::{WheelAction, cell_at, middle_paste_target, mouse_mods, wheel_action};
use crate::panes::{Separator, drag_ratio};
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
            self.end_sep_drag();
            self.end_edge_drag();
            return;
        }
        let (time, mods, hover) = self
            .ctx
            .input(|i| (i.time, i.modifiers, i.pointer.hover_pos()));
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

    /// The topmost pane under `pos` (the scratch terminal, if shown there):
    /// its terminal and grid rect.
    fn pane_at(&self, pos: Pos2) -> Option<(TerminalId, egui::Rect)> {
        self.geom
            .panes
            .iter()
            .rev()
            .find(|(_, _, outer)| outer.contains(pos))
            .map(|(t, inner, _)| (*t, *inner))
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

    /// A viewport row as an absolute selection line, the form
    /// `SelectTextAbs` takes.
    fn line_of(&self, term: TerminalId, row: u16) -> u64 {
        self.terms
            .get(&term)
            .map_or(0, |v| v.top_line() + u64::from(row))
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
        let Some((term, _)) = self.pane_at(pos) else {
            return;
        };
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
        let line = self.line_of(term, cell.1);
        let epoch = self.terms.get(&term).map_or(0, |v| v.epoch);
        let mut sel = Selection::new(term, epoch, (line, cell.0));
        match self.clicks.press(time, (line, cell.0)) {
            2 => {
                if let Some(v) = self.terms.get(&term) {
                    sel.extend_word(v.grid.row(cell.1));
                }
            }
            3 => sel.kind = SelKind::Line,
            _ => {}
        }
        self.selection = Some(sel);
        self.sel_drag = Some(term);
    }

    fn release(&mut self, pos: Pos2, button: PointerButton, mods: Modifiers) {
        if button == PointerButton::Primary {
            self.end_sep_drag();
            self.end_edge_drag();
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
        if self.drag_edge(pos) {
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
                let line = self.line_of(term, cell.1);
                if let Some(sel) = &mut self.selection {
                    sel.head = (line, cell.0);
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
                let Some(cell) = self.cell(term, pos) else {
                    return;
                };
                let kind = if up {
                    MouseKind::WheelUp
                } else {
                    MouseKind::WheelDown
                };
                for _ in 0..count.min(100) {
                    self.report(term, kind, 0, cell, keymods);
                }
            }
            Some(WheelAction::Arrows { up, count }) => {
                let key = if up {
                    egui::Key::ArrowUp
                } else {
                    egui::Key::ArrowDown
                };
                if let Some(seq) = key_to_bytes(key, Modifiers::NONE, &modes) {
                    let n = usize::try_from(count.min(300)).unwrap_or(0);
                    self.send(ClientMsg::Input {
                        term,
                        bytes: seq.repeat(n),
                    });
                }
            }
            Some(WheelAction::Scroll(delta)) => self.scroll(term, Some(delta)),
            None => {}
        }
    }

    pub(super) fn active_tab_id(&self) -> Option<TabId> {
        let ws = self.ws.as_ref()?;
        let i = usize::try_from(ws.active_tab).ok()?;
        ws.tabs.get(i).map(|t| t.id)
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

    /// The resize cursor over (or while dragging) a separator or the scratch
    /// terminal's bottom edge.
    fn resize_cursor(&self, hover: Option<Pos2>, layer: LayerId) {
        let hover = hover.filter(|p| self.on_panes(*p, layer));
        if self.scratch.edge_drag.is_some() || hover.is_some_and(|p| self.on_scratch_edge(p)) {
            self.ctx.set_cursor_icon(CursorIcon::ResizeVertical);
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
