//! The scrollbar model: thumb geometry, drag-to-offset mapping, paging, drag
//! steps and fade. Pure, so it is tested without a window; the window wires it
//! to the pointer and the protocol's relative scroll messages.

use egui::{Pos2, Rect, pos2, vec2};

/// Thumb width in points.
pub const THUMB_W: f32 = 6.0;
/// The thumb never shrinks below this height.
pub const MIN_THUMB_H: f32 = 20.0;
/// Seconds the bar stays fully visible after the last activity.
pub const HOLD_SECS: f64 = 1.0;
/// Seconds the bar takes to fade out after the hold.
pub const FADE_SECS: f64 = 0.25;
/// Repaint interval while fading (one frame at 60 Hz).
const FADE_FRAME_SECS: f64 = 1.0 / 60.0;
/// The pointer this close to the grid's right edge, in points, shows the bar.
pub const NEAR_EDGE: f32 = 24.0;

/// What the bar shows: the visible rows, the scrollback above them, and how
/// far back the view is (`display_offset`, 0 = live).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scrollback {
    /// Visible rows.
    pub rows: u16,
    /// Lines of scrollback above the visible rows.
    pub history: u32,
    /// `display_offset`: lines the view is scrolled back, 0 = live.
    pub offset: u32,
}

/// Whether a bar exists at all: there is scrollback and no alternate screen.
#[must_use]
pub fn shows(sb: &Scrollback, alt_screen: bool) -> bool {
    sb.history > 0 && !alt_screen
}

/// Whether a press at `pos` belongs to the bar in `lane`: the lane contains
/// it and the bar [`shows`]. Everywhere else the pane takes the press.
#[must_use]
pub fn lane_hit(lane: Rect, pos: Pos2, sb: &Scrollback, alt_screen: bool) -> bool {
    shows(sb, alt_screen) && lane.contains(pos)
}

/// Whether `pos`, over a pane whose grid rect is `inner`, is near enough the
/// grid's right edge to show the bar: in the lane, or within [`NEAR_EDGE`] of
/// the edge inside the grid's rows, up to the pane's outer right edge `outer`
/// (the padding right of the lane counts). The caller checks that the pane is
/// the topmost one under the pointer.
#[must_use]
pub fn near_edge(inner: Rect, lane: Rect, outer: Rect, pos: Pos2) -> bool {
    lane.contains(pos)
        || (inner.y_range().contains(pos.y)
            && pos.x >= inner.right() - NEAR_EDGE
            && pos.x <= outer.right().max(lane.right()))
}

fn thumb_height(lane: Rect, sb: &Scrollback) -> f32 {
    let rows = f64::from(sb.rows);
    let share = rows / (rows + f64::from(sb.history));
    // A share in 0..=1 of a lane height: the narrowing is harmless.
    #[allow(clippy::cast_possible_truncation)]
    let h = (f64::from(lane.height()) * share) as f32;
    h.max(MIN_THUMB_H).min(lane.height())
}

/// The thumb inside `lane`, or `None` without scrollback. Offset 0 sits at the
/// bottom, offset `history` at the top.
#[must_use]
pub fn thumb(lane: Rect, sb: &Scrollback) -> Option<Rect> {
    if sb.history == 0 {
        return None;
    }
    let h = thumb_height(lane, sb);
    let back = f64::from(sb.offset.min(sb.history)) / f64::from(sb.history);
    // A fraction of a lane height: the narrowing is harmless.
    #[allow(clippy::cast_possible_truncation)]
    let top = lane.top() + (f64::from(lane.height() - h) * (1.0 - back)) as f32;
    let x = lane.center().x - THUMB_W / 2.0;
    Some(Rect::from_min_size(pos2(x, top), vec2(THUMB_W, h)))
}

/// The offset for a thumb whose top is at `pointer_y - grab_dy`: the inverse of
/// [`thumb`], rounded and clamped to `0..=history`. Degenerate input (no
/// history, a thumb filling the lane, a NaN pointer) keeps the current offset.
#[must_use]
pub fn target_offset(lane: Rect, sb: &Scrollback, grab_dy: f32, pointer_y: f32) -> u32 {
    if sb.history == 0 {
        return 0;
    }
    let current = sb.offset.min(sb.history);
    let span = lane.height() - thumb_height(lane, sb);
    let top = pointer_y - grab_dy;
    if span <= 0.0 || top.is_nan() {
        return current;
    }
    let frac = (f64::from(top - lane.top()) / f64::from(span)).clamp(0.0, 1.0);
    let off = ((1.0 - frac) * f64::from(sb.history)).round();
    // Clamped to 0..=history above, so the cast is exact.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let off = off as u32;
    off.min(sb.history)
}

/// Rows to scroll for a click on the lane off the thumb: `+rows` above it
/// (older), `-rows` below it, 0 on it.
#[must_use]
pub fn page_delta(thumb: Rect, pointer_y: f32, rows: u16) -> i32 {
    if pointer_y < thumb.top() {
        i32::from(rows)
    } else if pointer_y > thumb.bottom() {
        -i32::from(rows)
    } else {
        0
    }
}

/// What a drag sends to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragStep {
    /// A relative scroll; positive is toward older lines.
    Scroll(i32),
    /// Jump to the live bottom.
    ToBottom,
    /// Nothing to send.
    None,
}

/// The message for moving the view from the last offset sent to `target`. The
/// caller then sets `sent = target`.
#[must_use]
pub fn drag_step(sent: u32, target: u32) -> DragStep {
    if target == 0 && sent != 0 {
        return DragStep::ToBottom;
    }
    let diff = i64::from(target) - i64::from(sent);
    match i32::try_from(diff) {
        Ok(0) => DragStep::None,
        Ok(d) => DragStep::Scroll(d),
        Err(_) if diff > 0 => DragStep::Scroll(i32::MAX),
        Err(_) => DragStep::Scroll(i32::MIN),
    }
}

/// The bar's opacity over time.
#[derive(Debug, Default, Clone, Copy)]
pub struct Fade {
    last_active: Option<f64>,
}

impl Fade {
    /// Opacity at `now` (seconds): 1.0 while `active` and for [`HOLD_SECS`]
    /// after, then linear to 0.0 over [`FADE_SECS`]; 0.0 before any activity.
    pub fn alpha(&mut self, now: f64, active: bool) -> f32 {
        if active {
            self.last_active = Some(now);
            return 1.0;
        }
        let Some(last) = self.last_active else {
            return 0.0;
        };
        let fade = (now - last - HOLD_SECS) / FADE_SECS;
        // In 0..=1 after the clamp: the narrowing is harmless.
        #[allow(clippy::cast_possible_truncation)]
        let a = (1.0 - fade.clamp(0.0, 1.0)) as f32;
        a
    }

    /// Seconds until the opacity next changes, or `None` once it is 0 (or was
    /// never raised).
    #[must_use]
    pub fn next_repaint(&self, now: f64) -> Option<f64> {
        let last = self.last_active?;
        let hold_end = last + HOLD_SECS;
        if now < hold_end {
            Some(hold_end - now)
        } else if now < hold_end + FADE_SECS {
            Some(FADE_FRAME_SECS)
        } else {
            None
        }
    }

    /// The repaint to ask for at `now`: none while the bar holds `steady`
    /// (scrolled back, pointer near the edge, thumb dragged), since leaving
    /// any of those brings its own frame; else [`Fade::next_repaint`], for the
    /// hold after a transient change and the fade itself.
    #[must_use]
    pub fn repaint_after(&self, now: f64, steady: bool) -> Option<f64> {
        if steady { None } else { self.next_repaint(now) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lane() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(8.0, 400.0))
    }

    fn sb(rows: u16, history: u32, offset: u32) -> Scrollback {
        Scrollback {
            rows,
            history,
            offset,
        }
    }

    #[test]
    fn lane_press_only_when_scrollable() {
        // A pane whose grid ends at x = 398, with its 8 pt lane right of it.
        let lane = Rect::from_min_max(pos2(398.0, 4.0), pos2(406.0, 316.0));
        let in_lane = pos2(402.0, 100.0);
        assert!(
            lane_hit(lane, in_lane, &sb(40, 360, 0), false),
            "scrollable"
        );
        assert!(
            !lane_hit(lane, in_lane, &sb(40, 360, 0), true),
            "alt screen"
        );
        assert!(!lane_hit(lane, in_lane, &sb(40, 0, 0), false), "no history");
        // One pixel left of the lane is the grid's last column: the pane's.
        let last_col = pos2(397.0, 100.0);
        assert!(!lane_hit(lane, last_col, &sb(40, 360, 0), false), "grid");
        assert!(!lane_hit(lane, pos2(402.0, 320.0), &sb(40, 360, 0), false));
    }

    #[test]
    fn lane_shows_near_the_right_edge() {
        let inner = Rect::from_min_max(pos2(4.0, 4.0), pos2(398.0, 316.0));
        let lane = Rect::from_min_max(pos2(398.0, 4.0), pos2(406.0, 316.0));
        let outer = Rect::from_min_max(pos2(0.0, 0.0), pos2(410.0, 320.0));
        let near = |p| near_edge(inner, lane, outer, p);
        assert!(near(pos2(402.0, 100.0)), "in the lane");
        assert!(near(pos2(408.0, 100.0)), "in the right padding");
        assert!(!near(pos2(408.0, 318.0)), "in the padding below the grid");
        assert!(near(pos2(398.0 - 24.0, 100.0)), "24 pt in");
        assert!(!near(pos2(398.0 - 25.0, 100.0)), "25 pt in");
        assert!(!near(pos2(390.0, 330.0)), "below the grid");
    }

    #[test]
    fn no_thumb_without_history() {
        assert!(thumb(lane(), &sb(40, 0, 0)).is_none());
        assert!(!shows(&sb(40, 0, 0), false));
        assert!(shows(&sb(40, 360, 0), false));
        assert!(!shows(&sb(40, 360, 0), true));
    }

    #[test]
    fn thumb_sits_at_the_bottom_when_live() {
        let t = thumb(lane(), &sb(40, 360, 0)).unwrap();
        assert!((t.height() - 40.0).abs() < 1e-4);
        assert!((t.bottom() - 400.0).abs() < 1e-4);
        assert!((t.width() - THUMB_W).abs() < 1e-4);
        assert!((t.center().x - 4.0).abs() < 1e-4);
    }

    #[test]
    fn thumb_sits_at_the_top_when_fully_back() {
        let t = thumb(lane(), &sb(40, 360, 360)).unwrap();
        assert!(t.top().abs() < 1e-4);
    }

    #[test]
    fn thumb_height_has_a_floor() {
        let t = thumb(lane(), &sb(10, 100_000, 0)).unwrap();
        assert!((t.height() - MIN_THUMB_H).abs() < 1e-4);
    }

    #[test]
    fn target_offset_inverts_thumb() {
        for offset in [0, 1, 180, 359, 360] {
            let s = sb(40, 360, offset);
            let t = thumb(lane(), &s).unwrap();
            assert_eq!(target_offset(lane(), &s, 0.0, t.top()), offset);
        }
    }

    #[test]
    fn target_offset_clamps_to_history() {
        let s = sb(40, 360, 100);
        assert_eq!(target_offset(lane(), &s, 0.0, -500.0), 360);
        assert_eq!(target_offset(lane(), &s, 0.0, 5000.0), 0);
    }

    #[test]
    fn target_offset_without_history_is_zero() {
        assert_eq!(target_offset(lane(), &sb(40, 0, 7), 0.0, 100.0), 0);
    }

    #[test]
    fn target_offset_keeps_the_offset_when_the_thumb_fills_the_lane() {
        // A 15 pt lane is below the thumb floor: the thumb is the whole lane.
        let small = Rect::from_min_size(pos2(0.0, 0.0), vec2(8.0, 15.0));
        assert_eq!(target_offset(small, &sb(40, 10, 4), 0.0, 10.0), 4);
        // A stale offset beyond history is clamped.
        assert_eq!(target_offset(small, &sb(40, 10, 99), 0.0, 10.0), 10);
    }

    #[test]
    fn target_offset_with_a_nan_pointer_keeps_the_offset() {
        assert_eq!(target_offset(lane(), &sb(40, 360, 50), 0.0, f32::NAN), 50);
        assert_eq!(target_offset(lane(), &sb(40, 360, 50), f32::NAN, 10.0), 50);
    }

    #[test]
    fn page_delta_pages_toward_the_click() {
        let t = Rect::from_min_size(pos2(1.0, 100.0), vec2(6.0, 40.0));
        assert_eq!(page_delta(t, 50.0, 40), 40);
        assert_eq!(page_delta(t, 300.0, 40), -40);
        assert_eq!(page_delta(t, 120.0, 40), 0);
    }

    #[test]
    fn drag_deltas_sum_to_the_target() {
        let mut sent = 100;
        let mut total = 0;
        let mut steps = Vec::new();
        for target in [120, 150, 150, 90] {
            let step = drag_step(sent, target);
            if let DragStep::Scroll(d) = step {
                total += d;
            }
            steps.push(step);
            sent = target;
        }
        assert_eq!(
            steps,
            [
                DragStep::Scroll(20),
                DragStep::Scroll(30),
                DragStep::None,
                DragStep::Scroll(-60)
            ]
        );
        assert_eq!(total, 90 - 100);
    }

    #[test]
    fn drag_to_bottom_is_scroll_to_bottom() {
        assert_eq!(drag_step(5, 0), DragStep::ToBottom);
        assert_eq!(drag_step(0, 0), DragStep::None);
    }

    #[test]
    fn fade_holds_then_fades() {
        let mut f = Fade::default();
        assert!((f.alpha(10.0, true) - 1.0).abs() < 1e-6);
        assert!((f.alpha(10.9, false) - 1.0).abs() < 1e-6);
        assert!((f.alpha(11.125, false) - 0.5).abs() < 1e-6);
        assert!(f.alpha(11.3, false).abs() < 1e-6);
        assert_eq!(f.next_repaint(11.3), None);
    }

    #[test]
    fn scrollbar_holding_steady_asks_for_no_repaint() {
        let mut f = Fade::default();
        f.alpha(10.0, true);
        assert_eq!(f.repaint_after(10.0, true), None, "steady");
        // A transient change (the offset moved) still waits out the hold.
        assert_eq!(f.repaint_after(10.0, false), Some(HOLD_SECS));
        // Then the fade asks frame by frame.
        assert_eq!(f.repaint_after(11.1, false), Some(FADE_FRAME_SECS));
        assert_eq!(f.repaint_after(11.3, false), None);
    }

    #[test]
    fn fade_is_clear_before_any_activity() {
        let f = Fade::default();
        assert_eq!(f.next_repaint(5.0), None);
        let mut f = f;
        assert!(f.alpha(5.0, false).abs() < 1e-6);
    }

    #[test]
    fn drag_step_saturates_huge_differences() {
        assert_eq!(drag_step(0, u32::MAX), DragStep::Scroll(i32::MAX));
        assert_eq!(drag_step(u32::MAX, 1), DragStep::Scroll(i32::MIN));
        // The edges of the i32 range are exact.
        assert_eq!(drag_step(0, 2_147_483_647), DragStep::Scroll(i32::MAX));
        assert_eq!(drag_step(1 << 31, 0), DragStep::ToBottom);
    }

    #[test]
    fn target_offset_inverts_thumb_with_a_long_history() {
        let history = 100_000;
        for offset in [0, 1, 50_000, 99_999, history] {
            let s = sb(24, history, offset);
            let top = thumb(lane(), &s).expect("a thumb").top();
            assert_eq!(target_offset(lane(), &s, 0.0, top), offset, "at {offset}");
        }
    }
}
