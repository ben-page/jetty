//! What the keyboard modes over a pane (the search bar, select mode) share:
//! when one ends, and the overlay each draws at its pane's top-right corner
//! (it never resizes the panes). Also entering and leaving Resize mode.

use egui::{Align2, Frame, Id, Ui, vec2};
use jetty_protocol::TerminalId;

use super::ClientApp;

/// Space between an overlay and its pane's top-right corner, in points.
const OVERLAY_MARGIN: f32 = 8.0;

impl ClientApp {
    /// Enters Resize mode on the active tab, or leaves it. It needs a focused
    /// pane, and not the scratch terminal holding the keyboard.
    pub(super) fn toggle_resize_mode(&mut self) {
        let next =
            if self.resize_mode.is_none() && self.focused.is_some() && !self.scratch_has_keys() {
                self.active_tab_id()
            } else {
                None
            };
        if next.is_some() {
            // One mode at a time (R-B4).
            self.end_modes();
        }
        self.resize_mode = next;
    }

    /// Draws `add_contents` in a popup frame at the top-right corner of
    /// `term`'s pane; nothing when the pane is not shown. `id` names the
    /// overlay's area.
    pub(super) fn pane_overlay(
        &self,
        ui: &Ui,
        term: TerminalId,
        id: &'static str,
        add_contents: impl FnOnce(&mut Ui),
    ) {
        let Some((_, _, outer)) = self.geom.panes.iter().find(|(t, _, _)| *t == term) else {
            return;
        };
        egui::Area::new(Id::unique(id))
            .pivot(Align2::RIGHT_TOP)
            .fixed_pos(outer.right_top() + vec2(-OVERLAY_MARGIN, OVERLAY_MARGIN))
            .interactable(false)
            .show(ui.ctx(), |ui| {
                Frame::popup(ui.style()).show(ui, add_contents);
            });
    }
}

/// Whether a keyboard mode on `term` ends: its terminal no longer has the
/// keyboard (`key_target`: it closed, or another pane or tab took over), a
/// dialog or the Overview is open, or the window is not focused.
pub(super) fn mode_ends(
    term: TerminalId,
    key_target: Option<TerminalId>,
    dialog_open: bool,
    window_focused: bool,
    overview_open: bool,
) -> bool {
    key_target != Some(term) || dialog_open || !window_focused || overview_open
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    #[test]
    fn a_mode_ends_when_its_terminal_goes() {
        assert!(!mode_ends(t(1), Some(t(1)), false, true, false));
        assert!(mode_ends(t(1), None, false, true, false), "terminal gone");
        assert!(
            mode_ends(t(1), Some(t(2)), false, true, false),
            "another pane or tab has the keyboard"
        );
    }

    #[test]
    fn a_mode_ends_on_a_dialog_focus_loss_or_the_overview() {
        assert!(mode_ends(t(1), Some(t(1)), true, true, false), "dialog");
        assert!(mode_ends(t(1), Some(t(1)), false, false, false), "focus");
        assert!(mode_ends(t(1), Some(t(1)), false, true, true), "Overview");
    }
}
