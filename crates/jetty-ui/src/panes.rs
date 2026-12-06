//! Split panes: separator hit rectangles, mapping a separator drag to a split
//! ratio, and the window-local ratio overrides (pure, tested).

use std::collections::HashMap;

use jetty_core::{Layout, Rect, SplitDir};
use jetty_protocol::{LayoutNode, LayoutView, TerminalId};

/// Width of a separator's grab area, in points.
pub const GRAB: f32 = 4.0;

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

/// Split ratios the user dragged in this window. The server has no message
/// for ratios, so they are kept here and applied to every layout the server
/// sends. A split is keyed by the first terminal of each side, which stays
/// stable when other panes are split or closed.
#[derive(Debug, Default)]
pub struct RatioOverrides(HashMap<(TerminalId, TerminalId), f32>);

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

    /// Forgets overrides whose split is in none of `layouts`.
    pub fn retain_in<'a>(&mut self, layouts: impl IntoIterator<Item = &'a LayoutView>) {
        if self.0.is_empty() {
            return;
        }
        let live: Vec<(TerminalId, TerminalId)> = layouts
            .into_iter()
            .flat_map(|l| separators(l, UNIT))
            .map(|s| (s.a, s.b))
            .collect();
        self.0.retain(|k, _| live.contains(k));
    }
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

    #[test]
    fn ratio_overrides_survive_a_new_layout_and_are_pruned() {
        let seps = separators(&sample(), area());
        let mut o = RatioOverrides::default();
        o.set(&seps[1], 0.7);

        // The server resends the layout (say, a title changed): 0.25 again.
        let mut fresh = sample();
        o.apply(&mut fresh);
        assert!((ratio_at(&fresh, 2) - 0.7).abs() < 1e-6);
        assert!((ratio_at(&fresh, 0) - 0.5).abs() < 1e-6, "others untouched");

        // Terminal 2 closed: the override no longer names a split.
        let mut gone = LayoutView::default();
        gone.nodes = vec![
            LayoutNode::Split {
                dir: WireDir::Right,
                ratio: 0.5,
            },
            LayoutNode::Leaf(t(1)),
            LayoutNode::Leaf(t(3)),
        ];
        o.retain_in([&gone]);
        o.apply(&mut gone);
        assert!((ratio_at(&gone, 0) - 0.5).abs() < 1e-6);
        assert!(o.0.is_empty());
    }
}
