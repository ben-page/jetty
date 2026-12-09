//! The scrollbar in the window: which pane's lane is under the pointer, a
//! press on it (drag the thumb or page the track), following a thumb drag,
//! and drawing each pane's bar with its fade. The model is `crate::scrollbar`.

use std::time::Duration;

use egui::{CornerRadius, Pos2, Rect, Ui, pos2};
use jetty_protocol::TerminalId;

use super::view::pane_lane;
use super::{ClientApp, ScrollDrag};
use crate::scrollbar::{
    DragStep, Fade, Scrollback, THUMB_W, drag_step, lane_hit, near_edge, page_delta, shows,
    target_offset, thumb,
};
use crate::term_view::TermView;

/// The track's opacity relative to the thumb's.
const TRACK_ALPHA: f32 = 0.5;

/// What `v`'s bar shows.
fn scrollback(v: &TermView) -> Scrollback {
    Scrollback {
        rows: v.grid.rows,
        history: v.history,
        offset: v.display_offset,
    }
}

/// `r` with every edge snapped to physical pixels, so a thumb in a lane whose
/// edge is not on a pixel does not shimmer.
fn snap_rect(r: Rect, ppp: f32) -> Rect {
    let snap = |v: f32| (v * ppp).round() / ppp;
    Rect::from_min_max(
        pos2(snap(r.min.x), snap(r.min.y)),
        pos2(snap(r.max.x), snap(r.max.y)),
    )
}

impl ClientApp {
    /// The topmost pane whose whole rect contains `pos` (the scratch
    /// terminal, if shown there).
    fn top_pane(&self, pos: Pos2) -> Option<&(TerminalId, Rect, Rect)> {
        self.geom
            .panes
            .iter()
            .rev()
            .find(|(_, _, outer)| outer.contains(pos))
    }

    /// The pane whose scrollbar lane is under `pos`, and that lane: only the
    /// topmost pane there, and only while its bar shows. Anywhere else a press
    /// goes to the pane (selection or a mouse report) as before.
    pub(super) fn lane_target(&self, pos: Pos2) -> Option<(TerminalId, Rect)> {
        let &(term, inner, outer) = self.top_pane(pos)?;
        let v = self.terms.get(&term)?;
        let lane = pane_lane(inner, outer)?;
        lane_hit(lane, pos, &scrollback(v), v.modes.alt_screen).then_some((term, lane))
    }

    /// A press on a scrollbar lane focuses its pane. The primary button on the
    /// thumb starts a drag; above or below it, pages. Returns whether the lane
    /// took the press (then nothing selects and nothing is reported).
    pub(super) fn press_lane(&mut self, pos: Pos2, primary: bool) -> bool {
        let Some((term, lane)) = self.lane_target(pos) else {
            return false;
        };
        self.click_focus(term);
        let Some(sb) = self.terms.get(&term).map(scrollback) else {
            return true;
        };
        if !primary {
            return true;
        }
        let Some(t) = thumb(lane, &sb) else {
            return true;
        };
        match page_delta(t, pos.y, sb.rows) {
            0 => {
                self.scroll_drag = Some(ScrollDrag {
                    term,
                    grab_dy: pos.y - t.top(),
                    sent: sb.offset,
                });
            }
            rows => self.scroll(term, Some(rows)),
        }
        true
    }

    /// Follows a thumb drag: scrolls by the difference from the offset last
    /// sent, or to the live bottom at the bottom. Returns whether a drag is in
    /// progress.
    pub(super) fn drag_scroll(&mut self, pos: Pos2) -> bool {
        let Some(mut drag) = self.scroll_drag else {
            return false;
        };
        let lane = self
            .geom
            .panes
            .iter()
            .find(|(t, _, _)| *t == drag.term)
            .and_then(|&(_, inner, outer)| pane_lane(inner, outer));
        if let (Some(lane), Some(v)) = (lane, self.terms.get(&drag.term)) {
            // The server's offset may lag the messages sent: count from `sent`.
            let sb = Scrollback {
                offset: drag.sent,
                ..scrollback(v)
            };
            let target = target_offset(lane, &sb, drag.grab_dy, pos.y);
            match drag_step(drag.sent, target) {
                DragStep::Scroll(d) => self.scroll(drag.term, Some(d)),
                DragStep::ToBottom => self.scroll(drag.term, None),
                DragStep::None => {}
            }
            drag.sent = target;
            self.scroll_drag = Some(drag);
        }
        true
    }

    /// Draws each pane's scrollbar (the scratch terminal's too). A bar is
    /// active while scrolled back, while its offset changes, while the pointer
    /// is near the grid's right edge or its thumb is dragged; it fades after.
    /// The track shows only while the lane is hovered.
    pub(super) fn draw_scrollbars(&mut self, ui: &Ui) {
        let (now, hover) = ui.input(|i| (i.time, i.pointer.hover_pos()));
        let layer = ui.layer_id();
        let hover = hover.filter(|p| self.ctx.layer_id_at(*p) == Some(layer));
        let hover_term = hover.and_then(|p| self.top_pane(p)).map(|(t, _, _)| *t);
        let visuals = ui.visuals();
        let (thumb_color, track_color) = (visuals.weak_text_color(), visuals.extreme_bg_color);
        let base = ui.painter();
        // The scratch terminal covers the top of the pane area, full width:
        // the tab's bars are clipped below it.
        let below_scratch = self.geom.scratch.map(|s| {
            let clip = base.clip_rect();
            base.with_clip_rect(Rect::from_min_max(pos2(clip.min.x, s.max.y), clip.max))
        });
        let tab_panes = self.geom.tab_panes().len();
        let dragged = self.scroll_drag.map(|d| d.term);
        let ppp = self.ppp;
        let mut next: Option<f64> = None;
        for (i, &(term, inner, outer)) in self.geom.panes.iter().enumerate() {
            let Some(v) = self.terms.get(&term) else {
                continue;
            };
            let sb = scrollback(v);
            if !shows(&sb, v.modes.alt_screen) {
                continue;
            }
            let Some(lane) = pane_lane(inner, outer) else {
                continue;
            };
            let here = hover.filter(|_| hover_term == Some(term));
            let (fade, seen) = self
                .scroll_fades
                .entry(term)
                .or_insert((Fade::default(), sb.offset));
            // Scrolled back, near the edge or dragged: each way out of these
            // brings its own frame, so they ask for no repaint.
            let steady = sb.offset > 0
                || here.is_some_and(|p| near_edge(inner, lane, p))
                || dragged == Some(term);
            let active = steady || sb.offset != *seen;
            *seen = sb.offset;
            let alpha = fade.alpha(now, active);
            if let Some(s) = fade.repaint_after(now, steady) {
                next = Some(next.map_or(s, |n| n.min(s)));
            }
            if alpha <= 0.0 {
                continue;
            }
            let painter = match &below_scratch {
                Some(clipped) if i < tab_panes => clipped,
                _ => base,
            };
            if here.is_some_and(|p| lane.contains(p)) {
                painter.rect_filled(
                    snap_rect(lane, ppp),
                    CornerRadius::ZERO,
                    track_color.gamma_multiply(alpha * TRACK_ALPHA),
                );
            }
            if let Some(t) = thumb(lane, &sb) {
                painter.rect_filled(
                    snap_rect(t, ppp),
                    CornerRadius::from(THUMB_W / 2.0),
                    thumb_color.gamma_multiply(alpha),
                );
            }
        }
        if let Some(after) = next.and_then(|s| Duration::try_from_secs_f64(s).ok()) {
            self.ctx.request_repaint_after(after);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    #[test]
    fn lane_thumb_snaps_to_pixels() {
        let r = Rect::from_min_max(pos2(398.3, 10.27), pos2(404.3, 50.9));
        let s = snap_rect(r, 1.1);
        for v in [s.min.x, s.min.y, s.max.x, s.max.y] {
            let px = v * 1.1;
            assert!((px - px.round()).abs() < 1e-3, "{v} is not on a pixel");
        }
        assert!((s.width() - r.width()).abs() <= 1.0 / 1.1 + 1e-4);
        assert_eq!(
            snap_rect(r, 1.0),
            Rect::from_min_max(pos2(398.0, 10.0), pos2(404.0, 51.0))
        );
    }
}
