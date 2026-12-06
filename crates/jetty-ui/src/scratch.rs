//! The drop-down scratch terminal: where it sits, how a drag of its bottom
//! edge maps to a height, and which terminal the keyboard drives (pure,
//! tested). The app draws it over the top of the pane area, below the tab bar.

use egui::{Rect, pos2};
use jetty_core::ClientState;
use jetty_protocol::{ScratchView, TerminalId};

use crate::panes::PANE_PAD;

/// The scratch terminal's rectangle in the pane `area`: top-anchored and full
/// width. Its height is `fraction` of the area (clamped to the allowed range;
/// NaN or infinite means the default), at least two rows of `cell_h_pt`-point
/// cells plus the pane padding, and never taller than the area.
#[must_use]
pub fn scratch_rect(area: Rect, fraction: f32, cell_h_pt: f32) -> Rect {
    let fraction = ClientState::default()
        .with_scratch_height(fraction)
        .scratch_height;
    let two_rows = 2.0 * cell_h_pt.max(0.0) + 2.0 * PANE_PAD;
    let h = (fraction * area.height())
        .max(two_rows)
        .min(area.height().max(0.0));
    Rect::from_min_max(area.min, pos2(area.max.x, area.min.y + h))
}

/// The height fraction a drag of the bottom edge to `pointer_y` asks for,
/// clamped to the allowed range (NaN means the default).
#[must_use]
pub fn fraction_at(area: Rect, pointer_y: f32) -> f32 {
    ClientState::default()
        .with_scratch_height((pointer_y - area.top()) / area.height())
        .scratch_height
}

/// The terminal keystrokes go to: the scratch terminal while it is shown and
/// has the keyboard, else the focused pane.
#[must_use]
pub fn key_target(
    focused: Option<TerminalId>,
    scratch: Option<&ScratchView>,
    scratch_focus: bool,
) -> Option<TerminalId> {
    match scratch {
        Some(s) if s.shown && scratch_focus => Some(s.term),
        _ => focused,
    }
}

/// Whether the scratch terminal has the keyboard after a new workspace view:
/// it takes it when it turns shown, loses it when it hides or is gone, and
/// otherwise keeps `current` (clicks move it in between).
#[must_use]
pub fn scratch_focus_after(
    prev: Option<&ScratchView>,
    next: Option<&ScratchView>,
    current: bool,
) -> bool {
    match next {
        Some(n) if n.shown => {
            let was_shown = prev.is_some_and(|p| p.shown && p.term == n.term);
            current || !was_shown
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

    const EPS: f32 = 1e-3;

    fn area() -> Rect {
        Rect::from_min_size(pos2(0.0, 40.0), vec2(800.0, 600.0))
    }

    fn scratch(term: u64, shown: bool) -> ScratchView {
        let mut s = ScratchView::default();
        s.term = TerminalId::from(term);
        s.shown = shown;
        s
    }

    #[test]
    fn scratch_rect_is_top_anchored_and_clamped() {
        let r = scratch_rect(area(), 0.4, 16.0);
        assert_eq!(r.min, pos2(0.0, 40.0));
        assert!((r.width() - 800.0).abs() < EPS, "{r:?}");
        assert!((r.height() - 240.0).abs() < EPS, "{r:?}");

        let low = scratch_rect(area(), 0.05, 16.0);
        assert_eq!(low.min, pos2(0.0, 40.0));
        assert!((low.height() - 0.15 * 600.0).abs() < EPS, "{low:?}");

        let high = scratch_rect(area(), 1.0, 16.0);
        assert!((high.height() - 0.90 * 600.0).abs() < EPS, "{high:?}");

        let nan = scratch_rect(area(), f32::NAN, 16.0);
        assert!((nan.height() - 0.40 * 600.0).abs() < EPS, "{nan:?}");
    }

    #[test]
    fn tiny_window_keeps_two_rows() {
        // 15% of 200 pt is 30 pt, less than two 16 pt rows plus padding.
        let small = Rect::from_min_size(pos2(0.0, 40.0), vec2(800.0, 200.0));
        let r = scratch_rect(small, 0.15, 16.0);
        assert!(r.height() >= 32.0, "{r:?}");
        assert!((r.height() - (32.0 + 2.0 * PANE_PAD)).abs() < EPS, "{r:?}");

        // An area too short for two rows: the scratch fills it, never more.
        let tiny = Rect::from_min_size(pos2(0.0, 40.0), vec2(800.0, 30.0));
        let r = scratch_rect(tiny, 0.4, 16.0);
        assert_eq!(r.min, tiny.min);
        assert!((r.height() - 30.0).abs() < EPS, "{r:?}");
        assert!(r.max.y <= tiny.max.y + EPS, "{r:?}");
    }

    #[test]
    fn drag_maps_pointer_to_fraction_and_clamps() {
        assert!((fraction_at(area(), 40.0 + 300.0) - 0.5).abs() < EPS);
        assert!((fraction_at(area(), 0.0) - 0.15).abs() < EPS);
        assert!((fraction_at(area(), 2000.0) - 0.90).abs() < EPS);
        assert!((fraction_at(area(), f32::NAN) - 0.40).abs() < EPS);
    }

    #[test]
    fn key_target_follows_scratch() {
        let pane = Some(TerminalId::from(1));
        let shown = scratch(9, true);
        let hidden = scratch(9, false);
        assert_eq!(
            key_target(pane, Some(&shown), true),
            Some(TerminalId::from(9)),
            "shown with focus: the scratch"
        );
        assert_eq!(
            key_target(pane, Some(&shown), false),
            pane,
            "shown without focus: the pane"
        );
        assert_eq!(
            key_target(pane, Some(&hidden), true),
            pane,
            "hidden: the pane, even with a stale flag"
        );
        assert_eq!(key_target(pane, None, true), pane, "no scratch: the pane");
        assert_eq!(key_target(None, None, false), None);
        assert_eq!(key_target(None, None, true), None);
    }

    #[test]
    fn scratch_focus_follows_visibility() {
        let shown = scratch(9, true);
        let hidden = scratch(9, false);
        let fresh = scratch(12, true);
        assert!(
            scratch_focus_after(None, Some(&shown), false),
            "first shown"
        );
        assert!(
            scratch_focus_after(Some(&hidden), Some(&shown), false),
            "turns shown"
        );
        assert!(
            !scratch_focus_after(Some(&shown), Some(&shown), false),
            "still shown: a click on a pane keeps the keyboard there"
        );
        assert!(scratch_focus_after(Some(&shown), Some(&shown), true));
        assert!(
            !scratch_focus_after(Some(&shown), Some(&hidden), true),
            "hides"
        );
        assert!(!scratch_focus_after(Some(&shown), None, true), "gone");
        assert!(
            scratch_focus_after(Some(&hidden), Some(&fresh), false),
            "a fresh scratch after a promotion"
        );
    }
}
