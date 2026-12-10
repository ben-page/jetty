//! The scrollbar in the window: which pane's lane is under the pointer, a
//! press on it (drag the thumb or page the track), following a thumb drag,
//! and drawing each pane's bar with its fade. The model is `crate::scrollbar`.

use std::time::Duration;

use egui::{CornerRadius, Pos2, Rect, Ui, pos2};
use jetty_protocol::{ClientMsg, TerminalId};

use super::view::pane_lane;
use super::{ClientApp, ScrollDrag};
use crate::scrollbar::{
    Fade, Scrollback, THUMB_W, lane_hit, near_edge, page_delta, shows, target_offset, thumb,
};
use crate::term_view::TermView;

/// The track's opacity relative to the thumb's.
const TRACK_ALPHA: f32 = 0.5;

/// What `v`'s bar shows.
fn scrollback(v: &TermView) -> Scrollback {
    Scrollback {
        rows: v.grid.rows(),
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
    /// The pane whose scrollbar lane is under `pos`, and that lane: only the
    /// topmost pane there, and only while its bar shows. Anywhere else a press
    /// goes to the pane (selection or a mouse report) as before.
    pub(super) fn lane_target(&self, pos: Pos2) -> Option<(TerminalId, Rect)> {
        let &(term, inner, outer) = self.top_pane(pos)?;
        let v = self.terms.get(&term)?;
        let lane = pane_lane(inner, outer)?;
        lane_hit(lane, pos, &scrollback(v), v.modes.alt_screen).then_some((term, lane))
    }

    /// A primary press on a scrollbar lane focuses its pane; on the thumb it
    /// starts a drag, above or below it pages. Returns whether the lane took
    /// the press (then nothing selects and nothing is reported).
    ///
    /// Only the primary button: the lane is part of the pane, so the other
    /// buttons take the pane's path (a middle press pastes there, as a middle
    /// click does anywhere in the pane, and the press agrees with the paste).
    pub(super) fn press_lane(&mut self, pos: Pos2) -> bool {
        let Some((term, lane)) = self.lane_target(pos) else {
            return false;
        };
        self.click_focus(term);
        let Some(sb) = self.terms.get(&term).map(scrollback) else {
            return true;
        };
        let Some(t) = thumb(lane, &sb) else {
            return true;
        };
        match page_delta(t, pos.y, sb.rows) {
            0 => {
                self.scroll_drag = Some(ScrollDrag {
                    term,
                    grab_dy: pos.y - t.top(),
                    last_sent: sb.offset,
                });
            }
            rows => self.scroll(term, Some(rows)),
        }
        true
    }

    /// Follows a thumb drag: asks the server for the absolute offset under the
    /// pointer, only when it differs from the one last sent, so each move
    /// lands the view exactly on the thumb's offset (a still pointer leaves
    /// the view anchored to its text). Returns whether a drag is in progress;
    /// a drag whose terminal left the layout or whose bar no longer shows
    /// (the alternate screen, cleared history) ends here.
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
        let (Some(lane), Some(v)) = (lane, self.terms.get(&drag.term)) else {
            // The terminal left the layout: the drag is over.
            self.scroll_drag = None;
            return false;
        };
        if !shows(&scrollback(v), v.modes.alt_screen) {
            // The bar is gone (alternate screen, history cleared): so is the drag.
            self.scroll_drag = None;
            return false;
        }
        // The server's offset may lag the messages sent: where the thumb
        // cannot move (degenerate geometry), keep the last offset asked for.
        let sb = Scrollback {
            offset: drag.last_sent,
            ..scrollback(v)
        };
        let target = target_offset(lane, &sb, drag.grab_dy, pos.y);
        if target != drag.last_sent {
            self.send(ClientMsg::ScrollToOffset {
                term: drag.term,
                offset: target,
            });
            drag.last_sent = target;
            self.scroll_drag = Some(drag);
        }
        true
    }

    /// Draws the tab's panes' scrollbars; call it before the scratch terminal
    /// is drawn, which then covers any bar under it.
    pub(super) fn draw_tab_scrollbars(&mut self, ui: &Ui) {
        self.draw_bars(ui, false);
    }

    /// Draws the scratch terminal's scrollbar; call it after the scratch
    /// terminal is drawn, so the bar is over its fill. Also brings the
    /// last-seen offsets up to date, so call it last.
    pub(super) fn draw_scratch_scrollbars(&mut self, ui: &Ui) {
        self.draw_bars(ui, true);
    }

    /// Draws the scrollbars of the tab's panes, or of the scratch terminal. A
    /// bar is active while scrolled back, while its offset changes, while the
    /// pointer is near the grid's right edge or its thumb is dragged; it fades
    /// after. The track shows only while the lane is hovered.
    fn draw_bars(&mut self, ui: &Ui, scratch: bool) {
        let (now, hover) = ui.input(|i| (i.time, i.pointer.hover_pos()));
        let layer = ui.layer_id();
        let hover = hover.filter(|p| self.ctx.layer_id_at(*p) == Some(layer));
        let hover_term = hover.and_then(|p| self.top_pane(p)).map(|(t, _, _)| *t);
        let visuals = ui.visuals();
        let (thumb_color, track_color) = (visuals.weak_text_color(), visuals.extreme_bg_color);
        let painter = ui.painter();
        let (tab, scratch_panes) = self.geom.panes.split_at(self.geom.tab_panes().len());
        let dragged = self.scroll_drag.map(|d| d.term);
        let ppp = self.ppp;
        let mut next: Option<f64> = None;
        for &(term, inner, outer) in if scratch { scratch_panes } else { tab } {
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
                || here.is_some_and(|p| near_edge(inner, lane, outer, p))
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
        // Panes skipped (hidden, alternate screen, no history) keep up with
        // their offset, so one coming back is not taken for a change. After
        // the scratch terminal's bar, the last to read them.
        if scratch {
            for (term, (_, seen)) in &mut self.scroll_fades {
                if let Some(v) = self.terms.get(term) {
                    *seen = v.display_offset;
                }
            }
        }
        if let Some(after) = next.and_then(|s| Duration::try_from_secs_f64(s).ok()) {
            self.ctx.request_repaint_after(after);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{split, term, term_view};
    use super::*;
    use crate::scrollbar::{FADE_SECS, HOLD_SECS};
    use egui::pos2;
    use jetty_protocol::SplitDir;

    /// Terminal 1 beside terminal 2; terminal 1 has 100 lines of scrollback,
    /// scrolled back `offset`.
    fn side_by_side(offset: u32) -> ClientApp {
        let mut app = ClientApp::for_test();
        app.show(split(SplitDir::Right, term(1), term(2)));
        app.add_term(term(1), term_view(80, 24, 100, offset));
        app.add_term(term(2), term_view(80, 24, 0, 0));
        app
    }

    /// One frame of the scrollbar drawing at `time`, the pointer moved to
    /// `hover` first: the repaint it asked for.
    fn draw(app: &mut ClientApp, time: f64, hover: Option<Pos2>) -> Duration {
        app.hover(time, hover);
        app.pass(time, |app, ui| {
            app.draw_tab_scrollbars(ui);
            app.draw_scratch_scrollbars(ui);
        })
    }

    fn scroll_to(app: &mut ClientApp, offset: u32) {
        if let Some(v) = app.terms.get_mut(&term(1)) {
            v.display_offset = offset;
        }
    }

    /// Far from every lane and grid edge.
    const AWAY: Pos2 = pos2(100.0, 100.0);

    #[test]
    fn a_bar_scrolled_back_asks_for_no_repaint() {
        let mut app = side_by_side(5);
        for t in [0.0, 0.5, 5.0] {
            assert_eq!(draw(&mut app, t, Some(AWAY)), Duration::MAX, "at {t}");
        }
    }

    #[test]
    fn a_bar_near_the_edge_asks_for_no_repaint() {
        let mut app = side_by_side(0);
        let (inner, outer) = app.pane_rects(term(1));
        let lane = pane_lane(inner, outer).expect("a lane");
        for (start, p) in [
            (0.0, lane.center()),
            (10.0, pos2(inner.right() - 2.0, inner.center().y)),
        ] {
            assert!(near_edge(inner, lane, outer, p));
            for t in [start, start + 0.5, start + 5.0] {
                assert_eq!(draw(&mut app, t, Some(p)), Duration::MAX, "{p:?} at {t}");
            }
        }
    }

    #[test]
    fn a_dragged_bar_asks_for_no_repaint() {
        let mut app = side_by_side(0);
        app.scroll_drag = Some(ScrollDrag {
            term: term(1),
            grab_dy: 0.0,
            last_sent: 0,
        });
        for t in [0.0, 0.5, 5.0] {
            assert_eq!(draw(&mut app, t, Some(AWAY)), Duration::MAX, "at {t}");
        }
    }

    #[test]
    fn an_offset_change_holds_then_fades_with_repaints() {
        let mut app = side_by_side(5);
        assert_eq!(draw(&mut app, 0.0, Some(AWAY)), Duration::MAX);
        // Back to the bottom: active this frame, not steady.
        scroll_to(&mut app, 0);
        let hold = draw(&mut app, 10.0, Some(AWAY));
        assert!((hold.as_secs_f64() - HOLD_SECS).abs() < 1e-6, "{hold:?}");
        // Fading: a frame at a time until it is gone.
        let fading = draw(&mut app, 10.0 + HOLD_SECS + FADE_SECS / 2.0, Some(AWAY));
        assert!(fading < Duration::from_millis(100), "{fading:?}");
        let gone = draw(&mut app, 10.0 + HOLD_SECS + FADE_SECS + 0.1, Some(AWAY));
        assert_eq!(gone, Duration::MAX);
    }

    #[test]
    fn leaving_the_edge_holds_then_fades() {
        let mut app = side_by_side(0);
        let (inner, outer) = app.pane_rects(term(1));
        let lane = pane_lane(inner, outer).expect("a lane");
        assert_eq!(draw(&mut app, 0.0, Some(lane.center())), Duration::MAX);
        let hold = draw(&mut app, 0.25, Some(AWAY));
        assert!(
            (hold.as_secs_f64() - (HOLD_SECS - 0.25)).abs() < 1e-6,
            "{hold:?}"
        );
    }

    #[test]
    fn a_bar_returning_from_the_alternate_screen_does_not_flash() {
        let mut app = side_by_side(2);
        assert_eq!(draw(&mut app, 0.0, Some(AWAY)), Duration::MAX);
        // On the alternate screen the bar is skipped while its offset changes.
        if let Some(v) = app.terms.get_mut(&term(1)) {
            v.modes.alt_screen = true;
            v.display_offset = 0;
        }
        assert_eq!(draw(&mut app, 10.0, Some(AWAY)), Duration::MAX);
        // Back on the primary screen at the offset it already has: not active.
        if let Some(v) = app.terms.get_mut(&term(1)) {
            v.modes.alt_screen = false;
        }
        assert_eq!(draw(&mut app, 20.0, Some(AWAY)), Duration::MAX);
    }

    #[test]
    fn hovering_the_right_padding_shows_the_bar() {
        let mut app = side_by_side(0);
        let (inner, outer) = app.pane_rects(term(1));
        let lane = pane_lane(inner, outer).expect("a lane");
        // Between the lane's right edge and the pane's outer edge.
        let pad = pos2(f32::midpoint(lane.right(), outer.right()), inner.center().y);
        assert!(outer.contains(pad) && !lane.contains(pad), "{pad:?}");
        assert_eq!(draw(&mut app, 0.0, Some(pad)), Duration::MAX);
        // Leaving it starts the hold: the bar was showing.
        let hold = draw(&mut app, 0.25, Some(AWAY));
        assert!(
            (hold.as_secs_f64() - (HOLD_SECS - 0.25)).abs() < 1e-6,
            "{hold:?}"
        );
    }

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
