//! The Overview preview's hold on its terminal's size (spec §5 of the UI
//! feedback design). While the keyboard is in the preview, the window
//! resizes the previewed terminal to the preview's fit, so what is typed
//! wraps inside the preview, and sends it again when the fit changes; the
//! pane pass (`view::pane_widgets`) sends no resize for a held terminal, so
//! the two never fight over its size.
//!
//! The hold ends when the keyboard leaves the preview, the preview moves to
//! another terminal, or the Overview closes (all found by
//! [`ClientApp::sync_preview_hold`] each frame, and by `close_overview` at
//! once), and when the window closes (`on_exit`). The window then forgets the
//! size it last sent for the terminal, so the pane pass sends the pane's size
//! on the next frame if the terminal is in this window's workspace; for any
//! other terminal it also sends `ReleasePreviewSize`, and the server tells the
//! terminal's own window (`ServerMsg::SizeReleased`, see
//! [`ClientApp::size_released`]), which sends its size again. A reconnect
//! drops the hold silently: the server ended it with the old connection.

use egui::Rect;
use jetty_protocol::{ClientMsg, TerminalId};

use super::ClientApp;
use crate::overview::overlay::OverviewState;

impl ClientApp {
    /// Starts, keeps, moves or ends the hold for this frame, from the
    /// Overview's keyboard focus and `grid`, the preview's grid rect (`None`
    /// while the Overview is closed). Runs before the pane pass.
    pub(super) fn sync_preview_hold(&mut self, grid: Option<Rect>) {
        let want = self
            .overview
            .as_ref()
            .and_then(OverviewState::typing_target)
            .zip(grid)
            .map(|(term, grid)| (term, self.preview_fit(grid)));
        if self.preview_hold.map(|(t, _)| t) != want.map(|(t, _)| t) {
            self.end_preview_hold();
        }
        if let Some((term, (cols, rows))) = want
            && self.preview_hold != want
        {
            self.preview_hold = want;
            self.send(ClientMsg::Resize { term, cols, rows });
        }
    }

    /// Ends the hold, if any: the pane pass sends the terminal's pane size
    /// again, and a terminal outside this window's workspace is released to
    /// the server.
    pub(super) fn end_preview_hold(&mut self) {
        let Some((term, _)) = self.preview_hold.take() else {
            return;
        };
        self.resizes.forget(term);
        if !self.in_workspace(term) {
            self.send(ClientMsg::ReleasePreviewSize { term });
        }
        self.ctx.request_repaint();
    }

    /// Whether the preview holds `term`'s size (the pane pass leaves it).
    pub(super) fn holds_size(&self, term: TerminalId) -> bool {
        self.preview_hold.is_some_and(|(t, _)| t == term)
    }

    /// Another window's preview let go of `term` (`ServerMsg::SizeReleased`):
    /// the pane pass sends its size again on the next frame.
    pub(super) fn size_released(&mut self, term: TerminalId) {
        self.resizes.forget(term);
        self.ctx.request_repaint();
    }
}
