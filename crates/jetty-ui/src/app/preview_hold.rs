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
//! once), and when the window closes (`on_exit`). The terminal then gets
//! back the size this window gives it (`restore_size`):
//! - a pane on screen: the window forgets the size it last sent, so the pane
//!   pass sends the pane's size on the next frame;
//! - a terminal of this workspace with no pane on screen (in a hidden tab, a
//!   hidden scratch terminal): the size last sent for it goes out again now
//!   (ruling R17), as no pane pass would send it;
//! - any other terminal: the window sends `ReleasePreviewSize`, and the server
//!   tells the terminal's own window (`ServerMsg::SizeReleased`, see
//!   [`ClientApp::size_released`]), which restores it the same way.
//!
//! A reconnect drops the hold silently: the server ended it with the old
//! connection.

use egui::Rect;
use jetty_protocol::{ClientMsg, TerminalId};

use super::ClientApp;
use crate::overview::overlay::OverviewState;

/// A hold's recorded size when nothing it gave is in force any more, so
/// [`ClientApp::sync_preview_hold`] sends the fit again: no fit is 0 columns
/// (`grid_dims` gives at least 2).
const UNSENT: (u16, u16) = (0, 0);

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
        self.restore_size(term);
        if !self.in_workspace(term) {
            self.send(ClientMsg::ReleasePreviewSize { term });
        }
    }

    /// Gives `term` back the size this window gives it (see the module
    /// docs): a pane on screen through the pane pass, a terminal of this
    /// workspace with no pane on screen by sending its last size now (the
    /// tracker keeps it, as sent); anything else is forgotten.
    fn restore_size(&mut self, term: TerminalId) {
        let on_screen = self.geom.panes.iter().any(|(t, _, _)| *t == term);
        match self.resizes.last(term) {
            Some((cols, rows)) if !on_screen && self.in_workspace(term) => {
                self.send(ClientMsg::Resize { term, cols, rows });
            }
            _ => self.resizes.forget(term),
        }
        self.ctx.request_repaint();
    }

    /// Whether the preview holds `term`'s size (the pane pass leaves it).
    pub(super) fn holds_size(&self, term: TerminalId) -> bool {
        self.preview_hold.is_some_and(|(t, _)| t == term)
    }

    /// Another window's preview let go of `term` (`ServerMsg::SizeReleased`),
    /// which is at that preview's size now: this window's own hold on it
    /// sends its fit again next frame; else `term` gets its size back as
    /// when a hold ends.
    pub(super) fn size_released(&mut self, term: TerminalId) {
        if let Some((held, size)) = &mut self.preview_hold
            && *held == term
        {
            *size = UNSENT;
            self.ctx.request_repaint();
            return;
        }
        self.restore_size(term);
    }
}
