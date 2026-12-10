//! The drags that resize things: a separator between panes (live while it
//! moves, one `SetRatio` to the server when it ends), the activity panel's
//! edge (live, saved once when it ends), ending every drag on a primary
//! release, and the resize cursor over a drag handle. `pointer` routes the
//! presses and motion here; the scratch terminal's bottom edge lives in
//! `scratch`.

use egui::{CursorIcon, LayerId, Pos2};
use jetty_config::SettingChange;
use jetty_protocol::{ClientMsg, LayoutNode, TabId};

use super::activity_view::min_grid_width;
use super::{ClientApp, PanelDrag, SepDrag};
use crate::panes::{Separator, panel_edge, panel_width_at};

impl ClientApp {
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
    pub(super) fn end_sep_drag(&mut self) {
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
    pub(super) fn set_ratio(&mut self, sep: &Separator, ratio: f32) {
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
    pub(super) fn start_panel_drag(&mut self, pos: Pos2) -> bool {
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
    pub(super) fn drag_panel(&mut self, pos: Pos2) -> bool {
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
    pub(super) fn resize_cursor(&self, hover: Option<Pos2>, layer: LayerId) {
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
