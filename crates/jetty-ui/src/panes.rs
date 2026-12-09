//! Split panes: separator hit rectangles, mapping a separator drag to a split
//! ratio, the ratio overrides held until the server has a dragged ratio, and
//! a pane's split between its terminal and its activity panel (pure, tested).

use std::collections::HashMap;

use jetty_config::{ACTIVITY_PANEL_WIDTH_MAX, ACTIVITY_PANEL_WIDTH_MIN, PanelSide};
use jetty_core::{FocusDir, Layout, Rect, SplitDir};
use jetty_protocol::{LayoutNode, LayoutView, TerminalId};

/// Width of a separator's grab area, in points.
pub const GRAB: f32 = 4.0;

/// Space between a pane's edge and its grid, in points.
pub const PANE_PAD: f32 = 4.0;

/// Width of the lane right of a terminal's grid where its scrollbar draws,
/// in points: the bar never covers text.
pub const SCROLL_LANE: f32 = 8.0;

/// The split ratio limits (the same as the server's).
const MIN_RATIO: f32 = 0.05;
const MAX_RATIO: f32 = 0.95;

/// One split's separator.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Separator {
    /// Preorder index of the split's node in the [`LayoutView`].
    pub node: usize,
    /// The split's direction (`Right`: a vertical line between left and right).
    pub dir: SplitDir,
    /// The grab rectangle, [`GRAB`] wide and centred on the boundary.
    pub grab: Rect,
    /// The area the split divides.
    pub area: Rect,
    /// The first terminal on the `a` (left/top) side.
    pub a: TerminalId,
    /// The first terminal on the `b` (right/bottom) side.
    pub b: TerminalId,
}

/// The separators of every split in `layout` laid out in `area`, in preorder.
/// An invalid layout has none.
#[must_use]
pub fn separators(layout: &LayoutView, area: Rect) -> Vec<Separator> {
    // Validating first bounds the recursion below (depth <= MAX_LAYOUT_DEPTH).
    let Ok(layout) = layout.to_layout() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut next = 0;
    walk(&layout, area, &mut next, &mut out);
    out
}

/// Adds the separators of `l` (whose preorder index is `*next`) to `out` and
/// returns its first terminal.
fn walk(l: &Layout, area: Rect, next: &mut usize, out: &mut Vec<Separator>) -> TerminalId {
    let node = *next;
    *next += 1;
    match l {
        Layout::Leaf(t) => (*t).into(),
        Layout::Split { dir, ratio, a, b } => {
            let (ra, rb, grab) = split_area(area, *dir, *ratio);
            let k = out.len();
            out.push(Separator {
                node,
                dir: *dir,
                grab,
                area,
                a: TerminalId::default(),
                b: TerminalId::default(),
            });
            let first_a = walk(a, ra, next, out);
            let first_b = walk(b, rb, next, out);
            out[k].a = first_a;
            out[k].b = first_b;
            first_a
        }
    }
}

/// The two halves of `area` (as `Layout::rects` computes them) and the grab
/// rectangle centred on the boundary between them.
fn split_area(area: Rect, dir: SplitDir, ratio: f32) -> (Rect, Rect, Rect) {
    match dir {
        SplitDir::Right => {
            let w = area.w * ratio;
            let a = Rect { w, ..area };
            let b = Rect {
                x: area.x + w,
                w: area.w - w,
                ..area
            };
            let grab = Rect {
                x: area.x + w - GRAB / 2.0,
                w: GRAB,
                ..area
            };
            (a, b, grab)
        }
        SplitDir::Down => {
            let h = area.h * ratio;
            let a = Rect { h, ..area };
            let b = Rect {
                y: area.y + h,
                h: area.h - h,
                ..area
            };
            let grab = Rect {
                y: area.y + h - GRAB / 2.0,
                h: GRAB,
                ..area
            };
            (a, b, grab)
        }
    }
}

/// The ratio a drag of `sep` to `pointer` (`x`, `y`) asks for, clamped to
/// the split limits (0.05..=0.95).
#[must_use]
pub fn drag_ratio(sep: &Separator, pointer: (f32, f32)) -> f32 {
    let (pos, start, len) = match sep.dir {
        SplitDir::Right => (pointer.0, sep.area.x, sep.area.w),
        SplitDir::Down => (pointer.1, sep.area.y, sep.area.h),
    };
    if !len.is_finite() || len <= 0.0 || !pos.is_finite() {
        return 0.5;
    }
    ((pos - start) / len).clamp(MIN_RATIO, MAX_RATIO)
}

/// Where moving the focused pane's edge in `dir` by `step_px` puts a split:
/// the separator of the innermost split that contains `focused` and runs
/// across `dir`'s axis (Left/Right: a `Right` split; Up/Down: a `Down`
/// split), and its new ratio, clamped to 0.05..=0.95. The separator moves
/// `step_px` in `dir`. `None` when no split matches (as tmux's
/// `resize-pane`), or `focused` is not in `layout`.
#[must_use]
pub fn nudge(
    layout: &LayoutView,
    area: Rect,
    focused: TerminalId,
    dir: FocusDir,
    step_px: f32,
) -> Option<(Separator, f32)> {
    let want = match dir {
        FocusDir::Left | FocusDir::Right => SplitDir::Right,
        FocusDir::Up | FocusDir::Down => SplitDir::Down,
    };
    let tree = layout.to_layout().ok()?;
    let node = innermost(&tree, focused, want, &mut 0).1?;
    let sep = separators(layout, area)
        .into_iter()
        .find(|s| s.node == node)?;
    let len = match sep.dir {
        SplitDir::Right => sep.area.w,
        SplitDir::Down => sep.area.h,
    };
    let Some(LayoutNode::Split { ratio, .. }) = layout.nodes.get(node) else {
        return None;
    };
    if !len.is_finite() || len <= 0.0 || !step_px.is_finite() {
        return None;
    }
    let sign = match dir {
        FocusDir::Right | FocusDir::Down => 1.0,
        FocusDir::Left | FocusDir::Up => -1.0,
    };
    Some((
        sep,
        (ratio + sign * step_px / len).clamp(MIN_RATIO, MAX_RATIO),
    ))
}

/// Whether `l` (whose preorder index is `*next`) contains `t`, and the
/// preorder index of the innermost split of direction `want` containing it.
fn innermost(l: &Layout, t: TerminalId, want: SplitDir, next: &mut usize) -> (bool, Option<usize>) {
    let node = *next;
    *next += 1;
    match l {
        Layout::Leaf(x) => (TerminalId::from(*x) == t, None),
        Layout::Split { dir, a, b, .. } => {
            let (in_a, found_a) = innermost(a, t, want, next);
            let (in_b, found_b) = innermost(b, t, want, next);
            let inside = in_a || in_b;
            let found = found_a.or(found_b);
            let found = if inside && found.is_none() && *dir == want {
                Some(node)
            } else {
                found
            };
            (inside, found)
        }
    }
}

/// Split ratios dragged in this window that the server does not have yet.
///
/// The server owns ratios (`ClientMsg::SetRatio`, sent once when a drag
/// ends). While dragging, and until the server's view carries the new
/// ratio, the local value is applied to every layout the server sends, so a
/// workspace update mid-drag (a title change) does not snap the split back.
/// A split is keyed by the first terminal of each side, which stays stable
/// when other panes are split or closed.
#[derive(Debug, Default)]
pub struct RatioOverrides(HashMap<(TerminalId, TerminalId), f32>);

/// Ratios closer than this are the same (both sides clamp the same way, so
/// a ratio the server stored comes back exactly; this only absorbs noise).
const RATIO_EPS: f32 = 1e-4;

/// Any area will do when only the split structure matters.
const UNIT: Rect = Rect {
    x: 0.0,
    y: 0.0,
    w: 1.0,
    h: 1.0,
};

impl RatioOverrides {
    /// Records `ratio` for `sep`.
    pub fn set(&mut self, sep: &Separator, ratio: f32) {
        self.0
            .insert((sep.a, sep.b), ratio.clamp(MIN_RATIO, MAX_RATIO));
    }

    /// Writes the recorded ratios into `layout`.
    pub fn apply(&self, layout: &mut LayoutView) {
        if self.0.is_empty() {
            return;
        }
        for sep in separators(layout, UNIT) {
            if let Some(&r) = self.0.get(&(sep.a, sep.b))
                && let Some(LayoutNode::Split { ratio, .. }) = layout.nodes.get_mut(sep.node)
            {
                *ratio = r;
            }
        }
    }

    /// Takes the layouts the server just sent: forgets each override the
    /// server has caught up with (its split carries the same ratio) or whose
    /// split is gone, and keeps the rest (a drag in progress, or a ratio
    /// sent but not yet reflected).
    pub fn reconcile<'a>(&mut self, layouts: impl IntoIterator<Item = &'a LayoutView>) {
        if self.0.is_empty() {
            return;
        }
        // (split key, the server's ratio for it)
        let server: Vec<((TerminalId, TerminalId), f32)> = layouts
            .into_iter()
            .flat_map(|l| {
                separators(l, UNIT)
                    .into_iter()
                    .filter_map(|s| match l.nodes.get(s.node) {
                        Some(LayoutNode::Split { ratio, .. }) => Some(((s.a, s.b), *ratio)),
                        _ => None,
                    })
            })
            .collect();
        self.0.retain(|key, ours| {
            server
                .iter()
                .find(|(k, _)| k == key)
                .is_some_and(|(_, theirs)| (theirs - *ours).abs() > RATIO_EPS)
        });
    }

    /// Forgets every override (after reconnecting).
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// True when no override is held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Splits `pane` into its terminal's rect and an activity panel `width`
/// wide on `side`. No panel (the whole pane for the terminal) when the
/// terminal would be left narrower than `min_grid`, so a narrow pane never
/// gets an unusable grid.
#[must_use]
pub fn panel_split(
    pane: egui::Rect,
    side: PanelSide,
    width: f32,
    min_grid: f32,
) -> (egui::Rect, Option<egui::Rect>) {
    if width.is_nan() || width <= 0.0 || pane.width() - width < min_grid {
        return (pane, None);
    }
    let left_side = side == PanelSide::Left;
    let x = if left_side {
        pane.left() + width
    } else {
        pane.right() - width
    };
    let (left, right) = (pane.with_max_x(x), pane.with_min_x(x));
    if left_side {
        (right, Some(left))
    } else {
        (left, Some(right))
    }
}

/// The narrowest activity panel, in points (the loader's lower bound).
pub const PANEL_MIN: f32 = ACTIVITY_PANEL_WIDTH_MIN;
/// The widest activity panel, in points (the loader's upper bound).
pub const PANEL_MAX: f32 = ACTIVITY_PANEL_WIDTH_MAX;

/// The drag handle of an activity `panel`: [`GRAB`] wide, centred on the edge
/// facing the terminal, full height.
#[must_use]
pub fn panel_edge(panel: egui::Rect, side: PanelSide) -> egui::Rect {
    let x = if side == PanelSide::Left {
        panel.right()
    } else {
        panel.left()
    };
    egui::Rect::from_min_max(
        egui::pos2(x - GRAB / 2.0, panel.top()),
        egui::pos2(x + GRAB / 2.0, panel.bottom()),
    )
}

/// The panel width a drag to `pointer_x` gives: the distance from the pointer
/// to the pane's outer edge on `side`, within [`PANEL_MIN`] and the smaller of
/// [`PANEL_MAX`] and what leaves the terminal `min_grid`. `pane` is the whole
/// pane (terminal plus panel). A pane too narrow for any panel width, or a
/// NaN pointer, gives `current`.
#[must_use]
pub fn panel_width_at(
    pane: egui::Rect,
    side: PanelSide,
    pointer_x: f32,
    min_grid: f32,
    current: f32,
) -> f32 {
    let mut max = PANEL_MAX.min(pane.width() - min_grid);
    // `panel_split` drops a panel when `pane.width() - width < min_grid`, and
    // float rounding can put the plain bound just on the wrong side of that.
    // Bounded: `max` starts at `PANEL_MAX` or at `pane.width() - min_grid`
    // rounded, which differs from the exact value by a few ulps of
    // `pane.width()`, so the loop runs a handful of times at most.
    let mut steps = 0_u32;
    while max.is_finite() && pane.width() - max < min_grid {
        max = max.next_down();
        steps += 1;
        debug_assert!(steps <= 64, "next_down loop ran {steps} steps");
    }
    if pointer_x.is_nan() || max.is_nan() || max < PANEL_MIN {
        return current;
    }
    let width = if side == PanelSide::Left {
        pointer_x - pane.left()
    } else {
        pane.right() - pointer_x
    };
    // Whole points: a fractional pointer must not put noise in the config.
    width.round().clamp(PANEL_MIN, max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_protocol::{LayoutNode, SplitDir as WireDir};

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    /// `1 | (2 over 3)`: right split at 0.5, the right half split down at 0.25.
    fn sample() -> LayoutView {
        let mut v = LayoutView::default();
        v.nodes = vec![
            LayoutNode::Split {
                dir: WireDir::Right,
                ratio: 0.5,
            },
            LayoutNode::Leaf(t(1)),
            LayoutNode::Split {
                dir: WireDir::Down,
                ratio: 0.25,
            },
            LayoutNode::Leaf(t(2)),
            LayoutNode::Leaf(t(3)),
        ];
        v
    }

    fn area() -> Rect {
        r(0.0, 0.0, 200.0, 100.0)
    }

    fn ratio_at(v: &LayoutView, node: usize) -> f32 {
        match v.nodes[node] {
            LayoutNode::Split { ratio, .. } => ratio,
            _ => panic!("node {node} is not a split"),
        }
    }

    #[test]
    fn separators_cover_each_split() {
        let seps = separators(&sample(), area());
        assert_eq!(seps.len(), 2);

        let root = seps[0];
        assert_eq!(root.node, 0);
        assert_eq!(root.dir, SplitDir::Right);
        assert_eq!(root.grab, r(98.0, 0.0, 4.0, 100.0));
        assert_eq!(root.area, area());
        assert_eq!((root.a, root.b), (t(1), t(2)));

        let inner = seps[1];
        assert_eq!(inner.node, 2);
        assert_eq!(inner.dir, SplitDir::Down);
        assert_eq!(inner.grab, r(100.0, 23.0, 100.0, 4.0));
        assert_eq!(inner.area, r(100.0, 0.0, 100.0, 100.0));
        assert_eq!((inner.a, inner.b), (t(2), t(3)));
    }

    #[test]
    fn a_single_terminal_or_a_bad_layout_has_no_separators() {
        let mut v = LayoutView::default();
        v.nodes = vec![LayoutNode::Leaf(t(1))];
        assert_eq!(separators(&v, area()), Vec::new());
        v.nodes.insert(
            0,
            LayoutNode::Split {
                dir: WireDir::Right,
                ratio: 0.5,
            },
        );
        assert_eq!(separators(&v, area()), Vec::new(), "truncated layout");
    }

    #[test]
    fn separator_drag_maps_to_ratio() {
        let seps = separators(&sample(), area());
        assert!((drag_ratio(&seps[0], (50.0, 10.0)) - 0.25).abs() < 1e-6);
        assert!((drag_ratio(&seps[0], (150.0, 99.0)) - 0.75).abs() < 1e-6);
        // The inner split spans y 0..100 of the right half.
        assert!((drag_ratio(&seps[1], (120.0, 60.0)) - 0.6).abs() < 1e-6);
        // Clamped to the split limits.
        assert!((drag_ratio(&seps[0], (-40.0, 0.0)) - 0.05).abs() < 1e-6);
        assert!((drag_ratio(&seps[1], (0.0, 500.0)) - 0.95).abs() < 1e-6);
    }

    fn with_root(ratio: f32, right: u64) -> LayoutView {
        let mut v = LayoutView::default();
        v.nodes = vec![
            LayoutNode::Split {
                dir: WireDir::Right,
                ratio,
            },
            LayoutNode::Leaf(t(1)),
            LayoutNode::Leaf(t(right)),
        ];
        v
    }

    #[test]
    fn ratio_override_lifecycle() {
        let seps = separators(&with_root(0.5, 2), area());
        let mut o = RatioOverrides::default();

        // Dragging: the local ratio wins over the server's stale view (a
        // title change resends the layout with 0.5).
        o.set(&seps[0], 0.7);
        let mut stale = with_root(0.5, 2);
        o.reconcile([&stale]);
        o.apply(&mut stale);
        assert!((ratio_at(&stale, 0) - 0.7).abs() < 1e-6);
        assert!(!o.is_empty());

        // Released and sent: once the server's view carries the ratio, the
        // override is dropped and the server's layout is used as is.
        let mut caught_up = with_root(0.7, 2);
        o.reconcile([&caught_up]);
        assert!(o.is_empty());
        o.apply(&mut caught_up);
        assert!((ratio_at(&caught_up, 0) - 0.7).abs() < 1e-6);

        // An override whose split is gone (terminal 2 closed) is dropped.
        o.set(&seps[0], 0.4);
        o.reconcile([&with_root(0.5, 3)]);
        assert!(o.is_empty());

        // Restart forgets everything.
        o.set(&seps[0], 0.4);
        o.clear();
        assert!(o.is_empty());
    }

    #[test]
    fn overrides_apply_only_to_their_split() {
        let seps = separators(&sample(), area());
        let mut o = RatioOverrides::default();
        o.set(&seps[1], 0.7);
        let mut fresh = sample();
        o.reconcile([&fresh]);
        o.apply(&mut fresh);
        assert!((ratio_at(&fresh, 2) - 0.7).abs() < 1e-6);
        assert!((ratio_at(&fresh, 0) - 0.5).abs() < 1e-6, "others untouched");
    }

    #[test]
    fn nudge_moves_the_innermost_matching_split() {
        // Terminal 2 is in the inner Down split and the root Right split.
        let (sep, r) = nudge(&sample(), area(), t(2), FocusDir::Down, 10.0).unwrap();
        assert_eq!(sep.node, 2);
        assert!((r - 0.35).abs() < 1e-6);
        let (sep, r) = nudge(&sample(), area(), t(2), FocusDir::Right, 20.0).unwrap();
        assert_eq!(sep.node, 0);
        assert!((r - 0.6).abs() < 1e-6);
        // Terminal 1 is only in the root split.
        let (sep, _) = nudge(&sample(), area(), t(1), FocusDir::Left, 1.0).unwrap();
        assert_eq!(sep.node, 0);
    }

    #[test]
    fn nudge_without_a_matching_split_is_none() {
        let mut one = LayoutView::default();
        one.nodes = vec![LayoutNode::Leaf(t(1))];
        assert_eq!(nudge(&one, area(), t(1), FocusDir::Right, 5.0), None);
        // Terminal 1 has no Down split; an unknown terminal has none at all.
        assert_eq!(nudge(&sample(), area(), t(1), FocusDir::Up, 5.0), None);
        assert_eq!(nudge(&sample(), area(), t(9), FocusDir::Right, 5.0), None);
        assert_eq!(
            nudge(&with_root(0.5, 2), area(), t(2), FocusDir::Down, 5.0),
            None
        );
    }

    #[test]
    fn nudge_clamps_at_the_limits() {
        let (_, hi) = nudge(&sample(), area(), t(1), FocusDir::Right, 1000.0).unwrap();
        assert!((hi - 0.95).abs() < 1e-6);
        let (_, lo) = nudge(&sample(), area(), t(1), FocusDir::Left, 1000.0).unwrap();
        assert!((lo - 0.05).abs() < 1e-6);
    }

    #[test]
    fn nudge_direction_moves_the_separator_that_way() {
        for (dir, t_id, up) in [
            (FocusDir::Right, 1, true),
            (FocusDir::Left, 1, false),
            (FocusDir::Down, 2, true),
            (FocusDir::Up, 2, false),
        ] {
            let before = match dir {
                FocusDir::Left | FocusDir::Right => 0.5,
                _ => 0.25,
            };
            let (_, r) = nudge(&sample(), area(), t(t_id), dir, 4.0).unwrap();
            assert_eq!(r > before, up, "{dir:?}");
        }
    }

    fn er(x: f32, y: f32, w: f32, h: f32) -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
    }

    #[test]
    fn panel_split_right_and_left() {
        let pane = er(100.0, 50.0, 800.0, 400.0);
        let (term, panel) = panel_split(pane, PanelSide::Right, 360.0, 160.0);
        assert_eq!(term, er(100.0, 50.0, 440.0, 400.0));
        assert_eq!(panel, Some(er(540.0, 50.0, 360.0, 400.0)));
        let (term, panel) = panel_split(pane, PanelSide::Left, 360.0, 160.0);
        assert_eq!(panel, Some(er(100.0, 50.0, 360.0, 400.0)));
        assert_eq!(term, er(460.0, 50.0, 440.0, 400.0));
        // Exactly the minimum grid width still gets a panel.
        let (term, panel) = panel_split(pane, PanelSide::Right, 640.0, 160.0);
        assert_eq!(term.width(), 160.0);
        assert!(panel.is_some());
    }

    #[test]
    fn panel_hidden_when_pane_too_narrow() {
        let pane = er(0.0, 0.0, 500.0, 300.0);
        for side in [PanelSide::Left, PanelSide::Right] {
            let (term, panel) = panel_split(pane, side, 360.0, 160.5);
            assert_eq!((term, panel), (pane, None), "{side:?}");
            // A panel wider than the pane.
            let (term, panel) = panel_split(pane, side, 600.0, 0.0);
            assert_eq!((term, panel), (pane, None), "{side:?}");
        }
    }

    #[test]
    fn panel_edge_faces_the_terminal() {
        let right = panel_edge(er(640.0, 50.0, 360.0, 400.0), PanelSide::Right);
        assert_eq!(right, er(638.0, 50.0, 4.0, 400.0));
        let left = panel_edge(er(100.0, 50.0, 360.0, 400.0), PanelSide::Left);
        assert_eq!(left, er(458.0, 50.0, 4.0, 400.0));
    }

    #[test]
    fn panel_width_at_follows_the_pointer() {
        let pane = er(100.0, 0.0, 1000.0, 400.0);
        assert_eq!(
            panel_width_at(pane, PanelSide::Right, 800.0, 200.0, 360.0),
            300.0
        );
        assert_eq!(
            panel_width_at(pane, PanelSide::Left, 500.0, 200.0, 360.0),
            400.0
        );
    }

    #[test]
    fn panel_width_at_rounds_a_fractional_pointer() {
        let pane = er(100.0, 0.0, 1000.0, 400.0);
        let got = panel_width_at(pane, PanelSide::Right, 800.4, 200.0, 360.0);
        assert_eq!(got, 300.0);
        let got = panel_width_at(pane, PanelSide::Left, 500.6, 200.0, 360.0);
        assert_eq!(got, 401.0);
    }

    #[test]
    fn panel_width_at_clamps() {
        let pane = er(100.0, 0.0, 1000.0, 400.0);
        assert_eq!(
            panel_width_at(pane, PanelSide::Right, 1090.0, 200.0, 360.0),
            160.0
        );
        assert_eq!(
            panel_width_at(pane, PanelSide::Right, 0.0, 200.0, 360.0),
            800.0
        );
        let wide = er(100.0, 0.0, 2000.0, 400.0);
        assert_eq!(
            panel_width_at(wide, PanelSide::Right, -5000.0, 200.0, 360.0),
            1200.0
        );
    }

    #[test]
    fn panel_width_at_never_drops_the_panel() {
        let pane = er(100.0, 0.0, 300.0, 400.0);
        for x in [0.0, 150.0, 399.0, 1000.0] {
            assert_eq!(
                panel_width_at(pane, PanelSide::Right, x, 200.0, 360.0),
                360.0
            );
        }
        assert_eq!(
            panel_width_at(pane, PanelSide::Right, f32::NAN, 200.0, 360.0),
            360.0
        );
        let ok = er(100.0, 0.0, 1000.0, 400.0);
        assert_eq!(
            panel_width_at(ok, PanelSide::Left, f32::NAN, 200.0, 360.0),
            360.0
        );
    }

    #[test]
    fn the_clamped_width_always_keeps_the_panel() {
        let mut checked = 0;
        for ppp in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
            for cell in [8.0_f32, 8.4, 9.0, 10.0, 12.0, 17.0] {
                let min_grid = (20.0 * cell + 1.0) / ppp + 2.0 * PANE_PAD;
                for w in [400.0_f32, 555.5, 800.0, 1000.0, 1333.3, 2000.0] {
                    for side in [PanelSide::Left, PanelSide::Right] {
                        let pane = er(37.3, 10.0, w, 300.0);
                        for x in [-1e6, 1e6] {
                            let width = panel_width_at(pane, side, x, min_grid, 360.0);
                            if pane.width() - min_grid < PANEL_MIN {
                                continue;
                            }
                            checked += 1;
                            assert!(
                                panel_split(pane, side, width, min_grid).1.is_some(),
                                "{ppp} {cell} {w} {side:?} {x}: width {width}"
                            );
                        }
                    }
                }
            }
        }
        assert!(checked > 100);
    }
}
