//! The drop-down scratch terminal in the window: its place in the pane
//! geometry, which terminal the keyboard drives, click focus, drawing (an
//! opaque fill, the grid, the bottom edge), dragging the bottom edge to
//! resize it, saving the new height off the UI thread, and promoting the
//! scratch terminal or a split pane to a tab.

use std::sync::Arc;
use std::thread;

use egui::{CornerRadius, Pos2, Rect, Stroke, Ui, pos2};
use jetty_core::{ClientState, ClientStateStore, NewerOnce};
use jetty_protocol::{ClientMsg, ScratchView, TerminalId, WorkspaceView};
use jetty_render::{TermCallback, ViewKey};

use super::ClientApp;
use super::commands::shows_in_tab;
use super::view::pane_grid_rect;
use super::workspaces::alone_in_tab;
use crate::chrome::color32;
use crate::scratch::{fraction_at, key_target, scratch_rect};

/// Height of the bottom edge that resizes the scratch terminal, in points.
const EDGE: f32 = 4.0;

/// The bottom edge band of the scratch terminal's rect.
fn edge_rect(scratch: Rect) -> Rect {
    Rect::from_min_max(pos2(scratch.min.x, scratch.max.y - EDGE), scratch.max)
}

/// Whether a selection in `sel_term` survives the new view `ws`: while a tab
/// shows the terminal, or it is the shown scratch terminal. False when
/// `sel_term` is the scratch terminal and the scratch is hidden or gone, so a
/// hidden scratch terminal's selection cannot be copied.
pub(super) fn selection_survives_scratch(sel_term: TerminalId, ws: &WorkspaceView) -> bool {
    let shown_scratch = ws
        .scratch
        .as_ref()
        .is_some_and(|s| s.shown && s.term == sel_term);
    shown_scratch || shows_in_tab(ws, sel_term)
}

/// Saves `state`; a refusal is logged, the first one to a newer file at `warn`, later ones at `debug`.
fn save_logged(store: &dyn ClientStateStore, newer: &NewerOnce, state: ClientState) {
    if let Err(e) = store.save(&state) {
        if newer.is_first(&e) {
            tracing::warn!(error = %e, "could not save the scratch terminal height");
        } else {
            tracing::debug!(error = %e, "could not save the scratch terminal height");
        }
    }
}

impl ClientApp {
    /// Promotes the scratch terminal to a tab, if the window has one.
    pub(super) fn promote_scratch(&mut self) {
        if self.ws.as_ref().is_some_and(|w| w.scratch.is_some()) {
            self.send(ClientMsg::PromoteScratch);
        }
    }

    /// Promotes split pane `term` to a tab, unless it is the scratch terminal
    /// or alone in its tab.
    pub(super) fn promote_pane(&mut self, term: TerminalId) {
        let promotable = self.ws.as_ref().is_some_and(|w| {
            w.scratch.as_ref().is_none_or(|s| s.term != term) && !alone_in_tab(w, term)
        });
        if promotable {
            self.send(ClientMsg::PromotePane { term });
        }
    }

    /// The scratch terminal, if it is shown.
    pub(super) fn shown_scratch(&self) -> Option<&ScratchView> {
        self.ws.as_ref()?.scratch.as_ref().filter(|s| s.shown)
    }

    /// The terminal keystrokes go to: the scratch terminal while it is shown
    /// and has the keyboard, else the focused pane.
    pub(super) fn key_target(&self) -> Option<TerminalId> {
        let scratch = self.ws.as_ref().and_then(|w| w.scratch.as_ref());
        key_target(self.focused, scratch, self.scratch.focus)
    }

    /// Whether the shown scratch terminal has the keyboard.
    pub(super) fn scratch_has_keys(&self) -> bool {
        self.scratch.focus && self.shown_scratch().is_some()
    }

    /// Appends the shown scratch terminal to the geometry, over the top of
    /// the pane area.
    pub(super) fn layout_scratch(&mut self) {
        self.geom.scratch = None;
        let Some(term) = self.shown_scratch().map(|s| s.term) else {
            return;
        };
        let cell_h_pt = self.cell_px.1 / self.ppp;
        let outer = scratch_rect(self.geom.area, self.client_state.scratch_height, cell_h_pt);
        self.geom
            .panes
            .push((term, pane_grid_rect(outer, self.ppp), outer));
        self.geom.scratch = Some(outer);
    }

    /// A click on `term` gives it the keyboard: the scratch terminal, or a
    /// pane (which leaves the scratch shown).
    pub(super) fn click_focus(&mut self, term: TerminalId) {
        if self.shown_scratch().is_some_and(|s| s.term == term) {
            self.scratch.focus = true;
        } else {
            self.scratch.focus = false;
            self.focus(term);
        }
    }

    /// Whether `pos` is on the scratch terminal's bottom edge.
    pub(super) fn on_scratch_edge(&self, pos: Pos2) -> bool {
        self.geom
            .scratch
            .is_some_and(|r| edge_rect(r).contains(pos))
    }

    /// Starts a drag of the bottom edge if `pos` is on it.
    pub(super) fn start_edge_drag(&mut self, pos: Pos2) -> bool {
        if !self.on_scratch_edge(pos) {
            return false;
        }
        self.scratch.edge_drag = Some(self.client_state.scratch_height);
        true
    }

    /// Follows an edge drag: the height changes live. Returns whether a drag
    /// is in progress.
    pub(super) fn drag_edge(&mut self, pos: Pos2) -> bool {
        if self.scratch.edge_drag.is_none() {
            return false;
        }
        let fraction = fraction_at(self.geom.area, pos.y);
        if self.shown_scratch().is_some()
            && (fraction - self.client_state.scratch_height).abs() > f32::EPSILON
        {
            self.client_state = self.client_state.with_scratch_height(fraction);
            self.geom.valid = false;
        }
        true
    }

    /// Ends an edge drag; if the height changed, saves it.
    pub(super) fn end_edge_drag(&mut self) {
        if let Some(start) = self.scratch.edge_drag.take()
            && (start - self.client_state.scratch_height).abs() > f32::EPSILON
        {
            self.save_client_state();
        }
    }

    /// Saves the client state on a short-lived thread (the UI never touches
    /// the filesystem or waits on it).
    fn save_client_state(&self) {
        let store = Arc::clone(&self.client_state_store);
        let newer = Arc::clone(&self.client_state_newer);
        let state = self.client_state;
        let spawned = thread::Builder::new()
            .name("jetty-save-state".into())
            .spawn(move || {
                save_logged(&*store, &newer, state);
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "could not save the scratch terminal height");
        }
    }

    /// Draws the shown scratch terminal over the panes: an opaque fill, its
    /// grid, and a line on its bottom edge (in the accent colour while it has
    /// the keyboard).
    pub(super) fn draw_scratch(&self, ui: &Ui) {
        let Some(&(term, inner, outer)) = self.geom.scratch_pane() else {
            return;
        };
        let painter = ui.painter();
        painter.rect_filled(
            outer,
            CornerRadius::ZERO,
            color32(self.settings.colors.background),
        );
        if self.terms.contains_key(&term) {
            painter.add(egui_wgpu::Callback::new_paint_callback(
                inner,
                TermCallback {
                    key: ViewKey::Terminal(term),
                },
            ));
        }
        let line = if self.scratch.focus {
            ui.visuals().selection.bg_fill
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke.color
        };
        painter.hline(
            outer.x_range(),
            outer.bottom() - 0.5,
            Stroke::new(1.0, line),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_core::StoreError;
    use jetty_protocol::{LayoutNode, TabView};
    use std::sync::Mutex;

    /// Refuses every save as a newer file refuses it.
    struct NewerStore;

    impl ClientStateStore for NewerStore {
        fn load(&self) -> Result<ClientState, StoreError> {
            Ok(ClientState::default())
        }
        fn save(&self, _: &ClientState) -> Result<(), StoreError> {
            Err(StoreError::Newer {
                path: "client.json".into(),
                found: 9,
                supported: 1,
            })
        }
    }

    #[test]
    fn a_newer_store_file_is_warned_about_once() {
        #[derive(Clone, Default)]
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Buf {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buf = Buf::default();
        let sink = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(move || sink.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let newer = NewerOnce::new();
            let state = ClientState::default();
            save_logged(&NewerStore, &newer, state);
            save_logged(&NewerStore, &newer, state);
        });
        let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert_eq!(log.matches("WARN").count(), 1, "{log}");
        assert_eq!(log.matches("DEBUG").count(), 1, "{log}");
    }

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    /// One tab showing terminal 1, and scratch terminal 9 if `scratch`
    /// says whether it is shown.
    fn ws(scratch: Option<bool>) -> WorkspaceView {
        let mut ws = WorkspaceView::default();
        let mut tab = TabView::default();
        tab.layout.nodes.push(LayoutNode::Leaf(t(1)));
        ws.tabs.push(tab);
        ws.scratch = scratch.map(|shown| {
            let mut s = ScratchView::default();
            s.term = t(9);
            s.shown = shown;
            s
        });
        ws
    }

    #[test]
    fn hidden_scratch_selection_is_dropped() {
        assert!(selection_survives_scratch(t(9), &ws(Some(true))), "shown");
        assert!(
            !selection_survives_scratch(t(9), &ws(Some(false))),
            "hidden"
        );
        assert!(!selection_survives_scratch(t(9), &ws(None)), "gone");
        // A tab's terminal keeps its selection whatever the scratch does.
        for scratch in [Some(true), Some(false), None] {
            assert!(selection_survives_scratch(t(1), &ws(scratch)));
        }
        assert!(!selection_survives_scratch(t(2), &ws(None)), "a gone pane");
    }
}
