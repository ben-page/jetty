//! Split-pane layout tree for a tab: pure geometry and structure.

use crate::ids::TerminalId;

/// Direction of a split: the new terminal goes to the right or below.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDir {
    /// Side by side; the new terminal is on the right.
    Right,
    /// Stacked; the new terminal is below.
    Down,
}

/// Direction of keyboard focus movement between terminals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusDir {
    /// Towards smaller x.
    Left,
    /// Towards larger x.
    Right,
    /// Towards smaller y.
    Up,
    /// Towards larger y.
    Down,
}

/// An axis-aligned rectangle in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

/// Outcome of [`Layout::remove`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removal {
    /// The terminal was removed and its parent split collapsed.
    Removed,
    /// The terminal is the only one; the layout is unchanged (caller deletes the tab).
    WasLast,
    /// The terminal is not in the layout.
    NotFound,
}

/// A binary split tree whose leaves are terminals.
#[derive(Clone, Debug, PartialEq)]
pub enum Layout {
    /// A single terminal.
    Leaf(TerminalId),
    /// Two subtrees divided along `dir`; `ratio` is the share of `a`.
    Split {
        /// Split direction.
        dir: SplitDir,
        /// Fraction of the area given to `a`, within 0.05..=0.95.
        ratio: f32,
        /// First (left/top) subtree.
        a: Box<Layout>,
        /// Second (right/bottom) subtree.
        b: Box<Layout>,
    },
}

/// Deepest a terminal may sit in a layout (a lone terminal is at depth 0;
/// each split it is inside adds one). Well below what the wire format accepts
/// (`jetty_protocol::MAX_LAYOUT_DEPTH`, 64), so a layout the server builds
/// always reaches the client.
pub const MAX_SPLIT_DEPTH: usize = 32;

const MIN_RATIO: f32 = 0.05;
const MAX_RATIO: f32 = 0.95;
/// Tolerance for edge adjacency in [`Layout::neighbor`], in logical pixels.
/// Pane edges are sums of f32 products along different paths of the tree;
/// at a few thousand pixels their rounding error passes 1e-3, while real
/// gaps between panes are whole pixels.
const EPS: f32 = 0.5;

impl Layout {
    /// A layout holding a single terminal.
    #[must_use]
    pub fn leaf(t: TerminalId) -> Self {
        Self::Leaf(t)
    }

    /// Whether `t` is somewhere in this tree.
    fn contains(&self, t: TerminalId) -> bool {
        match self {
            Self::Leaf(id) => *id == t,
            Self::Split { a, b, .. } => a.contains(t) || b.contains(t),
        }
    }

    /// How many splits `t` is nested in (0 for a lone terminal); `None` if
    /// `t` is not in the tree.
    #[must_use]
    pub fn depth_of(&self, t: TerminalId) -> Option<usize> {
        match self {
            Self::Leaf(id) => (*id == t).then_some(0),
            Self::Split { a, b, .. } => a.depth_of(t).or_else(|| b.depth_of(t)).map(|d| d + 1),
        }
    }

    /// Splits `target` in two at ratio 0.5, placing `new` right of / below it.
    /// Returns false if `target` is not in the tree.
    pub fn split(&mut self, target: TerminalId, dir: SplitDir, new: TerminalId) -> bool {
        match self {
            Self::Leaf(id) if *id == target => {
                *self = Self::Split {
                    dir,
                    ratio: 0.5,
                    a: Box::new(Self::Leaf(target)),
                    b: Box::new(Self::Leaf(new)),
                };
                true
            }
            Self::Leaf(_) => false,
            Self::Split { a, b, .. } => a.split(target, dir, new) || b.split(target, dir, new),
        }
    }

    /// Removes `target`, collapsing its parent split into the sibling.
    pub fn remove(&mut self, target: TerminalId) -> Removal {
        if let Self::Leaf(id) = self {
            return if *id == target {
                Removal::WasLast
            } else {
                Removal::NotFound
            };
        }
        if self.remove_inner(target) {
            Removal::Removed
        } else {
            Removal::NotFound
        }
    }

    /// Removes `target` from a split tree; `self` must be a `Split` or a
    /// subtree of one. Returns whether it was found.
    fn remove_inner(&mut self, target: TerminalId) -> bool {
        let Self::Split { a, b, .. } = self else {
            return false;
        };
        if matches!(**a, Self::Leaf(id) if id == target) {
            let sibling = std::mem::replace(&mut **b, Self::Leaf(target));
            *self = sibling;
            return true;
        }
        if matches!(**b, Self::Leaf(id) if id == target) {
            let sibling = std::mem::replace(&mut **a, Self::Leaf(target));
            *self = sibling;
            return true;
        }
        a.remove_inner(target) || b.remove_inner(target)
    }

    /// All terminals in reading order (left/top first).
    #[must_use]
    pub fn terminals(&self) -> Vec<TerminalId> {
        let mut out = Vec::new();
        self.collect_terminals(&mut out);
        out
    }

    fn collect_terminals(&self, out: &mut Vec<TerminalId>) {
        match self {
            Self::Leaf(id) => out.push(*id),
            Self::Split { a, b, .. } => {
                a.collect_terminals(out);
                b.collect_terminals(out);
            }
        }
    }

    /// The rectangle of every terminal within `area`, in reading order.
    #[must_use]
    pub fn rects(&self, area: Rect) -> Vec<(TerminalId, Rect)> {
        let mut out = Vec::new();
        self.collect_rects(area, &mut out);
        out
    }

    fn collect_rects(&self, area: Rect, out: &mut Vec<(TerminalId, Rect)>) {
        match self {
            Self::Leaf(id) => out.push((*id, area)),
            Self::Split { dir, ratio, a, b } => {
                let (ra, rb) = match dir {
                    SplitDir::Right => {
                        let w = area.w * ratio;
                        (
                            Rect { w, ..area },
                            Rect {
                                x: area.x + w,
                                w: area.w - w,
                                ..area
                            },
                        )
                    }
                    SplitDir::Down => {
                        let h = area.h * ratio;
                        (
                            Rect { h, ..area },
                            Rect {
                                y: area.y + h,
                                h: area.h - h,
                                ..area
                            },
                        )
                    }
                };
                a.collect_rects(ra, out);
                b.collect_rects(rb, out);
            }
        }
    }

    /// Sets the ratio of the split separating `a` from `b` (their lowest
    /// common ancestor), clamped to 0.05..=0.95. No-op if there is no such
    /// split or `ratio` is NaN.
    pub fn set_ratio_at(&mut self, a: TerminalId, b: TerminalId, ratio: f32) {
        if ratio.is_nan() || a == b {
            return;
        }
        let Self::Split {
            ratio: r,
            a: left,
            b: right,
            ..
        } = self
        else {
            return;
        };
        let (a_left, a_right) = (left.contains(a), right.contains(a));
        let (b_left, b_right) = (left.contains(b), right.contains(b));
        if (a_left && b_right) || (a_right && b_left) {
            *r = ratio.clamp(MIN_RATIO, MAX_RATIO);
        } else if a_left && b_left {
            left.set_ratio_at(a, b, ratio);
        } else if a_right && b_right {
            right.set_ratio_at(a, b, ratio);
        }
    }

    /// The terminal adjacent to `from` in direction `dir` within `area`:
    /// the one sharing an edge with the largest perpendicular overlap (ties go
    /// to the first in reading order). `None` at the edge or if `from` is absent.
    #[must_use]
    pub fn neighbor(&self, from: TerminalId, dir: FocusDir, area: Rect) -> Option<TerminalId> {
        let rects = self.rects(area);
        let (_, f) = rects.iter().find(|(id, _)| *id == from)?;
        let mut best: Option<(TerminalId, f32)> = None;
        for (id, r) in &rects {
            if *id == from {
                continue;
            }
            let (touches, overlap) = match dir {
                FocusDir::Left => (
                    (r.x + r.w - f.x).abs() < EPS,
                    span_overlap(f.y, f.h, r.y, r.h),
                ),
                FocusDir::Right => (
                    (r.x - (f.x + f.w)).abs() < EPS,
                    span_overlap(f.y, f.h, r.y, r.h),
                ),
                FocusDir::Up => (
                    (r.y + r.h - f.y).abs() < EPS,
                    span_overlap(f.x, f.w, r.x, r.w),
                ),
                FocusDir::Down => (
                    (r.y - (f.y + f.h)).abs() < EPS,
                    span_overlap(f.x, f.w, r.x, r.w),
                ),
            };
            if touches && overlap > EPS && best.is_none_or(|(_, o)| overlap > o) {
                best = Some((*id, overlap));
            }
        }
        best.map(|(id, _)| id)
    }
}

/// Length of the overlap of spans `[s1, s1+l1]` and `[s2, s2+l2]` (may be <= 0).
fn span_overlap(s1: f32, l1: f32, s2: f32, l2: f32) -> f32 {
    (s1 + l1).min(s2 + l2) - s1.max(s2)
}

/// Converts a cell count to `u16`, saturating; NaN and negatives give 0.
fn to_u16(v: f32) -> u16 {
    if v.is_nan() {
        return 0;
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "value is clamped to 0..=u16::MAX and non-NaN, so the cast is lossless"
    )]
    let n = v.clamp(0.0, f32::from(u16::MAX)) as u16;
    n
}

/// Pure: cell-size → grid dims, min 2 cols × 1 row. Non-positive or
/// non-finite cell sizes give the minimum.
#[must_use]
pub fn grid_dims(rect: Rect, cell_w: f32, cell_h: f32) -> (u16, u16) {
    let dim = |len: f32, cell: f32| {
        if cell.is_finite() && cell > 0.0 {
            to_u16((len / cell).floor())
        } else {
            0
        }
    };
    (dim(rect.w, cell_w).max(2), dim(rect.h, cell_h).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    fn area() -> Rect {
        Rect {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 50.0,
        }
    }

    fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    /// A | B on top, C | D below: A=1 B=2 C=3 D=4.
    fn grid() -> Layout {
        let mut l = Layout::leaf(t(1));
        assert!(l.split(t(1), SplitDir::Down, t(3)));
        assert!(l.split(t(1), SplitDir::Right, t(2)));
        assert!(l.split(t(3), SplitDir::Right, t(4)));
        l
    }

    #[test]
    fn split_right_halves_area() {
        let mut l = Layout::leaf(t(1));
        assert!(l.split(t(1), SplitDir::Right, t(2)));
        assert_eq!(
            l.rects(area()),
            vec![
                (t(1), r(0.0, 0.0, 50.0, 50.0)),
                (t(2), r(50.0, 0.0, 50.0, 50.0))
            ]
        );
    }

    #[test]
    fn split_down_halves_area() {
        let mut l = Layout::leaf(t(1));
        assert!(l.split(t(1), SplitDir::Down, t(2)));
        assert_eq!(
            l.rects(area()),
            vec![
                (t(1), r(0.0, 0.0, 100.0, 25.0)),
                (t(2), r(0.0, 25.0, 100.0, 25.0))
            ]
        );
    }

    #[test]
    fn split_unknown_target_returns_false() {
        let mut l = Layout::leaf(t(1));
        assert!(!l.split(t(9), SplitDir::Right, t(2)));
        assert_eq!(l, Layout::Leaf(t(1)));
    }

    #[test]
    fn nested_split_order_is_reading_order() {
        let l = grid();
        assert_eq!(l.terminals(), vec![t(1), t(2), t(3), t(4)]);
        let ids: Vec<_> = l.rects(area()).into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, l.terminals());
    }

    #[test]
    fn remove_collapses_parent() {
        let mut l = Layout::leaf(t(1));
        l.split(t(1), SplitDir::Right, t(2));
        assert_eq!(l.remove(t(2)), Removal::Removed);
        assert_eq!(l, Layout::Leaf(t(1)));
    }

    #[test]
    fn remove_nested_keeps_siblings() {
        let mut l = grid();
        assert_eq!(l.remove(t(2)), Removal::Removed);
        assert_eq!(l.terminals(), vec![t(1), t(3), t(4)]);
        assert_eq!(l.remove(t(9)), Removal::NotFound);
    }

    #[test]
    fn remove_last_reports_was_last() {
        let mut l = Layout::leaf(t(1));
        assert_eq!(l.remove(t(1)), Removal::WasLast);
        assert_eq!(l, Layout::Leaf(t(1)));
        assert_eq!(l.remove(t(2)), Removal::NotFound);
    }

    fn root_ratio(l: &Layout) -> f32 {
        match l {
            Layout::Split { ratio, .. } => *ratio,
            Layout::Leaf(_) => panic!("not a split"),
        }
    }

    #[test]
    fn ratio_is_clamped() {
        let mut l = Layout::leaf(t(1));
        l.split(t(1), SplitDir::Right, t(2));
        l.set_ratio_at(t(1), t(2), 0.0);
        assert!((root_ratio(&l) - 0.05).abs() < f32::EPSILON);
        l.set_ratio_at(t(2), t(1), 2.0);
        assert!((root_ratio(&l) - 0.95).abs() < f32::EPSILON);
        l.set_ratio_at(t(1), t(2), f32::NAN);
        assert!((root_ratio(&l) - 0.95).abs() < f32::EPSILON);
    }

    #[test]
    fn set_ratio_targets_lowest_common_ancestor() {
        let mut l = grid();
        // 3 and 4 are separated by the lower split only.
        l.set_ratio_at(t(3), t(4), 0.25);
        assert!((root_ratio(&l) - 0.5).abs() < f32::EPSILON);
        let rects = l.rects(area());
        assert_eq!(rects[2].1, r(0.0, 25.0, 25.0, 25.0));
        // 1 and 4 are separated by the root split.
        l.set_ratio_at(t(1), t(4), 0.2);
        assert!((root_ratio(&l) - 0.2).abs() < f32::EPSILON);
        // Unknown terminal: no-op.
        l.set_ratio_at(t(1), t(9), 0.7);
        assert!((root_ratio(&l) - 0.2).abs() < f32::EPSILON);
    }

    #[test]
    fn neighbor_left_right_up_down() {
        let l = grid();
        let a = area();
        assert_eq!(l.neighbor(t(1), FocusDir::Right, a), Some(t(2)));
        assert_eq!(l.neighbor(t(2), FocusDir::Left, a), Some(t(1)));
        assert_eq!(l.neighbor(t(1), FocusDir::Down, a), Some(t(3)));
        assert_eq!(l.neighbor(t(4), FocusDir::Up, a), Some(t(2)));
        assert_eq!(l.neighbor(t(4), FocusDir::Left, a), Some(t(3)));
        assert_eq!(l.neighbor(t(3), FocusDir::Right, a), Some(t(4)));
        // Edges.
        assert_eq!(l.neighbor(t(1), FocusDir::Left, a), None);
        assert_eq!(l.neighbor(t(1), FocusDir::Up, a), None);
        assert_eq!(l.neighbor(t(4), FocusDir::Right, a), None);
        assert_eq!(l.neighbor(t(4), FocusDir::Down, a), None);
        // Absent terminal.
        assert_eq!(l.neighbor(t(9), FocusDir::Left, a), None);
    }

    #[test]
    fn neighbor_picks_largest_overlap() {
        // Left pane A beside a column of B (top, small) over C (bottom, large).
        let mut l = Layout::leaf(t(1));
        l.split(t(1), SplitDir::Right, t(2));
        l.split(t(2), SplitDir::Down, t(3));
        l.set_ratio_at(t(2), t(3), 0.2);
        assert_eq!(l.neighbor(t(1), FocusDir::Right, area()), Some(t(3)));
    }

    #[test]
    fn grid_dims_respects_minimum() {
        assert_eq!(grid_dims(r(0.0, 0.0, 1.0, 1.0), 8.0, 16.0), (2, 1));
        assert_eq!(grid_dims(r(0.0, 0.0, 100.0, 50.0), 10.0, 10.0), (10, 5));
        assert_eq!(grid_dims(r(0.0, 0.0, 100.0, 50.0), 0.0, f32::NAN), (2, 1));
        assert_eq!(
            grid_dims(r(0.0, 0.0, 1e9, 1e9), 1.0, 1.0),
            (u16::MAX, u16::MAX)
        );
    }

    #[test]
    fn neighbor_tolerates_float_error_at_4000_px() {
        // B is the innermost right pane of a deep chain in the left half;
        // its right edge, summed along that chain in f32, misses C's left
        // edge by about 0.0015 px at these coordinates.
        let split = |ratio: f32, a: Layout, b: Layout| Layout::Split {
            dir: SplitDir::Right,
            ratio,
            a: Box::new(a),
            b: Box::new(b),
        };
        let chain = [0.69, 0.34, 0.82, 0.20, 0.06]
            .iter()
            .enumerate()
            .rev()
            .fold(Layout::leaf(t(100)), |inner, (i, r)| {
                split(*r, Layout::leaf(t(10 + u64::try_from(i).unwrap())), inner)
            });
        let l = split(0.40, chain, Layout::leaf(t(200)));
        let area = r(4000.0, 0.0, 3999.5, 2000.0);
        assert_eq!(l.neighbor(t(100), FocusDir::Right, area), Some(t(200)));
        assert_eq!(l.neighbor(t(200), FocusDir::Left, area), Some(t(100)));
    }
}
