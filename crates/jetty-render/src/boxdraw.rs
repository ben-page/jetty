//! Procedural box drawing (U+2500-257F) and block elements (U+2580-259F), pure geometry.
//!
//! Segments are rectangles in cell-relative units (0..1 on both axes) so they meet the cell
//! edges exactly and neighbouring cells join without gaps. The renderer snaps them to whole
//! pixels with [`Segment::to_px`] (minimum 1 px thick).
//!
//! Approximations (documented):
//! - Rounded corners U+256D-2570 are drawn as the square light corners.
//! - Dashed lines (U+2504-250B, U+254C-254F) are 2/3/4 dashes per cell, tiling across cells.
//! - Double-line junctions: corners are exact; T-junctions and crosses that mix double arms
//!   are drawn as overlapping strokes (the centre is not hollowed out).
//! - Diagonals U+2571-2573 are not drawn here (`None`): the font renders them.

use std::sync::OnceLock;

/// A filled rectangle in cell-relative units; `alpha` scales the foreground (shades).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    /// Left edge.
    pub x0: f32,
    /// Top edge.
    pub y0: f32,
    /// Right edge.
    pub x1: f32,
    /// Bottom edge.
    pub y1: f32,
    /// Opacity of the foreground color, 0..=1.
    pub alpha: f32,
}

impl Segment {
    const fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self {
            x0,
            y0,
            x1,
            y1,
            alpha: 1.0,
        }
    }

    /// Pixel rect `(x, y, w, h)` for a cell of `cw` x `ch` px at `origin`, edges rounded to
    /// whole pixels and at least 1 px thick. `None` if empty.
    #[must_use]
    pub fn to_px(&self, origin: [f32; 2], cw: f32, ch: f32) -> Option<[f32; 4]> {
        let snap = |a: f32, b: f32, base: f32, len: f32| {
            let lo = (base + a * len).round();
            let hi = (base + b * len).round().max(lo + 1.0);
            (lo, hi - lo)
        };
        if self.x1 <= self.x0 || self.y1 <= self.y0 {
            return None;
        }
        let (x, w) = snap(self.x0, self.x1, origin[0], cw);
        let (y, h) = snap(self.y0, self.y1, origin[1], ch);
        Some([x, y, w, h])
    }
}

/// Light stroke thickness as a fraction of the cell width (vertical strokes).
const LIGHT_X: f32 = 0.1;
/// Light stroke thickness as a fraction of the cell height (horizontal strokes).
const LIGHT_Y: f32 = 0.055;
const C: f32 = 0.5;

static TABLE: OnceLock<Vec<Vec<Segment>>> = OnceLock::new();

const FIRST: u32 = 0x2500;
const LAST: u32 = 0x259F;

/// Segments drawing `ch`, or `None` if the font should draw it (not a box/block glyph, or one
/// of the unsupported diagonals).
#[must_use]
pub fn box_segments(ch: char) -> Option<&'static [Segment]> {
    let cp = ch as u32;
    if !(FIRST..=LAST).contains(&cp) {
        return None;
    }
    let table = TABLE.get_or_init(|| (FIRST..=LAST).map(build).collect());
    let v = &table[(cp - FIRST) as usize];
    if v.is_empty() {
        None
    } else {
        Some(v.as_slice())
    }
}

/// Arm weights `[left, right, up, down]`: 0 none, 1 light, 2 heavy, 3 double.
fn arms(cp: u32) -> Option<[u8; 4]> {
    const T: [[u8; 4]; 0x4C] = [
        [1, 1, 0, 0],
        [2, 2, 0, 0],
        [0, 0, 1, 1],
        [0, 0, 2, 2], // 2500-2503
        [0; 4],
        [0; 4],
        [0; 4],
        [0; 4],
        [0; 4],
        [0; 4],
        [0; 4],
        [0; 4], // dashes 2504-250B
        [0, 1, 0, 1],
        [0, 2, 0, 1],
        [0, 1, 0, 2],
        [0, 2, 0, 2], // 250C-250F
        [1, 0, 0, 1],
        [2, 0, 0, 1],
        [1, 0, 0, 2],
        [2, 0, 0, 2], // 2510-2513
        [0, 1, 1, 0],
        [0, 2, 1, 0],
        [0, 1, 2, 0],
        [0, 2, 2, 0], // 2514-2517
        [1, 0, 1, 0],
        [2, 0, 1, 0],
        [1, 0, 2, 0],
        [2, 0, 2, 0], // 2518-251B
        [0, 1, 1, 1],
        [0, 2, 1, 1],
        [0, 1, 2, 1],
        [0, 1, 1, 2], // 251C-251F
        [0, 1, 2, 2],
        [0, 2, 2, 1],
        [0, 2, 1, 2],
        [0, 2, 2, 2], // 2520-2523
        [1, 0, 1, 1],
        [2, 0, 1, 1],
        [1, 0, 2, 1],
        [1, 0, 1, 2], // 2524-2527
        [1, 0, 2, 2],
        [2, 0, 2, 1],
        [2, 0, 1, 2],
        [2, 0, 2, 2], // 2528-252B
        [1, 1, 0, 1],
        [2, 1, 0, 1],
        [1, 2, 0, 1],
        [2, 2, 0, 1], // 252C-252F
        [1, 1, 0, 2],
        [2, 1, 0, 2],
        [1, 2, 0, 2],
        [2, 2, 0, 2], // 2530-2533
        [1, 1, 1, 0],
        [2, 1, 1, 0],
        [1, 2, 1, 0],
        [2, 2, 1, 0], // 2534-2537
        [1, 1, 2, 0],
        [2, 1, 2, 0],
        [1, 2, 2, 0],
        [2, 2, 2, 0], // 2538-253B
        [1, 1, 1, 1],
        [2, 1, 1, 1],
        [1, 2, 1, 1],
        [2, 2, 1, 1], // 253C-253F
        [1, 1, 2, 1],
        [1, 1, 1, 2],
        [1, 1, 2, 2],
        [2, 1, 2, 1], // 2540-2543
        [1, 2, 2, 1],
        [2, 1, 1, 2],
        [1, 2, 1, 2],
        [2, 2, 2, 1], // 2544-2547
        [2, 2, 1, 2],
        [2, 1, 2, 2],
        [1, 2, 2, 2],
        [2, 2, 2, 2], // 2548-254B
    ];
    const D: [[u8; 4]; 0x21] = [
        [0; 4],
        [0; 4],
        [0; 4],
        [0; 4], // dashes 254C-254F
        [3, 3, 0, 0],
        [0, 0, 3, 3],
        [0, 3, 0, 1],
        [0, 1, 0, 3], // 2550-2553
        [0, 3, 0, 3],
        [3, 0, 0, 1],
        [1, 0, 0, 3],
        [3, 0, 0, 3], // 2554-2557
        [0, 3, 1, 0],
        [0, 1, 3, 0],
        [0, 3, 3, 0],
        [3, 0, 1, 0], // 2558-255B
        [1, 0, 3, 0],
        [3, 0, 3, 0],
        [0, 3, 1, 1],
        [0, 1, 3, 3], // 255C-255F
        [0, 3, 3, 3],
        [3, 0, 1, 1],
        [1, 0, 3, 3],
        [3, 0, 3, 3], // 2560-2563
        [3, 3, 0, 1],
        [1, 1, 0, 3],
        [3, 3, 0, 3],
        [3, 3, 1, 0], // 2564-2567
        [1, 1, 3, 0],
        [3, 3, 3, 0],
        [3, 3, 1, 1],
        [1, 1, 3, 3], // 2568-256B
        [3, 3, 3, 3], // 256C
    ];
    const TAIL: [[u8; 4]; 0x0F] = [
        [0, 1, 0, 1],
        [1, 0, 0, 1],
        [1, 0, 1, 0],
        [0, 1, 1, 0], // rounded 256D-2570
        [0; 4],
        [0; 4],
        [0; 4], // diagonals 2571-2573
        [1, 0, 0, 0],
        [0, 0, 1, 0],
        [0, 1, 0, 0],
        [0, 0, 0, 1], // 2574-2577
        [2, 0, 0, 0],
        [0, 0, 2, 0],
        [0, 2, 0, 0],
        [0, 0, 0, 2], // 2578-257B
    ];
    let w = match cp {
        0x2500..=0x254B => T[(cp - 0x2500) as usize],
        0x254C..=0x256C => D[(cp - 0x254C) as usize],
        0x256D..=0x257B => TAIL[(cp - 0x256D) as usize],
        0x257C => [1, 2, 0, 0],
        0x257D => [0, 0, 1, 2],
        0x257E => [2, 1, 0, 0],
        0x257F => [0, 0, 2, 1],
        _ => return None,
    };
    if w == [0; 4] { None } else { Some(w) }
}

/// Stroke offsets (from the centre line) in units of the light thickness: `(lo, hi)`.
fn strokes(weight: u8) -> &'static [(f32, f32)] {
    match weight {
        1 => &[(-0.5, 0.5)],
        2 => &[(-1.0, 1.0)],
        3 => &[(-1.5, -0.5), (0.5, 1.5)],
        _ => &[],
    }
}

fn build(cp: u32) -> Vec<Segment> {
    if let Some(r) = block(cp) {
        return r;
    }
    if let Some(d) = dashes(cp) {
        return d;
    }
    let Some([l, r, u, d]) = arms(cp) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    // Horizontal arms: strokes are offset in y (unit LIGHT_Y); extents come from vertical strokes (unit LIGHT_X).
    axis(&mut out, [l, r], [u, d], LIGHT_Y, LIGHT_X, true);
    axis(&mut out, [u, d], [l, r], LIGHT_X, LIGHT_Y, false);
    out
}

/// Emits one axis of arms. `across` is the thickness unit of this axis' strokes and `perp` the
/// unit of the perpendicular strokes (which set where the arms stop at a corner or T).
fn axis(
    out: &mut Vec<Segment>,
    arm: [u8; 2],
    perp: [u8; 2],
    across: f32,
    perp_unit: f32,
    horizontal: bool,
) {
    let mut push = |a0: f32, a1: f32, o0: f32, o1: f32| {
        let (o0, o1) = (C + o0 * across, C + o1 * across);
        out.push(if horizontal {
            Segment::new(a0, o0, a1, o1)
        } else {
            Segment::new(o0, a0, o1, a1)
        });
    };
    let [neg, pos] = arm;
    if neg == 0 && pos == 0 {
        return;
    }
    // Perpendicular group: the heavier of the two sides sets the extents.
    let pw = perp[0].max(perp[1]);
    let pstrokes = strokes(pw);
    let one_side = match (perp[0] > 0, perp[1] > 0) {
        (true, false) => -1.0,
        (false, true) => 1.0,
        _ => 0.0,
    };
    if neg == pos {
        for &(lo, hi) in strokes(neg) {
            push(0.0, 1.0, lo, hi);
        }
        return;
    }
    for (is_pos, w) in [(false, neg), (true, pos)] {
        if w == 0 {
            continue;
        }
        let opposite = if is_pos { neg } else { pos };
        for &(lo, hi) in strokes(w) {
            let inner = one_side != 0.0 && (lo + hi) * one_side > 0.0;
            // Where the arm stops on the centre side.
            let edge = if opposite > 0 || pstrokes.is_empty() {
                C
            } else if is_pos {
                let k = if inner {
                    pstrokes.last().map_or(0.0, |s| s.0)
                } else {
                    pstrokes[0].0
                };
                C + k * perp_unit
            } else {
                let k = if inner {
                    pstrokes[0].1
                } else {
                    pstrokes.last().map_or(0.0, |s| s.1)
                };
                C + k * perp_unit
            };
            if is_pos {
                push(edge, 1.0, lo, hi);
            } else {
                push(0.0, edge, lo, hi);
            }
        }
    }
}

fn dashes(cp: u32) -> Option<Vec<Segment>> {
    // (count, heavy, vertical)
    let (n, heavy, vertical): (u8, bool, bool) = match cp {
        0x2504 => (3, false, false),
        0x2505 => (3, true, false),
        0x2506 => (3, false, true),
        0x2507 => (3, true, true),
        0x2508 => (4, false, false),
        0x2509 => (4, true, false),
        0x250A => (4, false, true),
        0x250B => (4, true, true),
        0x254C => (2, false, false),
        0x254D => (2, true, false),
        0x254E => (2, false, true),
        0x254F => (2, true, true),
        _ => return None,
    };
    let unit = if vertical { LIGHT_X } else { LIGHT_Y };
    let half = if heavy { unit } else { unit / 2.0 };
    let step = 1.0 / f32::from(n);
    let gap = step / 4.0; // half a gap at each end, so dashes tile across cells
    Some(
        (0..n)
            .map(|i| {
                let a0 = f32::from(i) * step + gap / 2.0;
                let a1 = f32::from(i + 1) * step - gap / 2.0;
                if vertical {
                    Segment::new(C - half, a0, C + half, a1)
                } else {
                    Segment::new(a0, C - half, a1, C + half)
                }
            })
            .collect(),
    )
}

fn block(cp: u32) -> Option<Vec<Segment>> {
    let r = |x0, y0, x1, y1| Segment::new(x0, y0, x1, y1);
    let shade = |a: f32| Segment {
        alpha: a,
        ..Segment::new(0.0, 0.0, 1.0, 1.0)
    };
    let eighth = |n: u32| n as f32 / 8.0;
    Some(match cp {
        0x2580 => vec![r(0.0, 0.0, 1.0, 0.5)],
        0x2581..=0x2588 => vec![r(0.0, 1.0 - eighth(cp - 0x2580), 1.0, 1.0)],
        0x2589..=0x258F => vec![r(0.0, 0.0, eighth(0x2590 - cp), 1.0)],
        0x2590 => vec![r(0.5, 0.0, 1.0, 1.0)],
        0x2591 => vec![shade(0.25)],
        0x2592 => vec![shade(0.5)],
        0x2593 => vec![shade(0.75)],
        0x2594 => vec![r(0.0, 0.0, 1.0, 0.125)],
        0x2595 => vec![r(0.875, 0.0, 1.0, 1.0)],
        0x2596..=0x259F => {
            // Quadrant bitmask: UL=1, UR=2, LL=4, LR=8.
            let mask = match cp {
                0x2596 => 4,
                0x2597 => 8,
                0x2598 => 1,
                0x2599 => 1 | 4 | 8,
                0x259A => 1 | 8,
                0x259B => 1 | 2 | 4,
                0x259C => 1 | 2 | 8,
                0x259D => 2,
                0x259E => 2 | 4,
                _ => 2 | 4 | 8,
            };
            let mut v = Vec::new();
            for (bit, x, y) in [(1, 0.0, 0.0), (2, 0.5, 0.0), (4, 0.0, 0.5), (8, 0.5, 0.5)] {
                if mask & bit != 0 {
                    v.push(r(x, y, x + 0.5, y + 0.5));
                }
            }
            v
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn box_light_horizontal_spans_cell_width() {
        let s = box_segments('\u{2500}').unwrap();
        let min = s.iter().map(|g| g.x0).fold(f32::MAX, f32::min);
        let max = s.iter().map(|g| g.x1).fold(f32::MIN, f32::max);
        assert_eq!((min, max), (0.0, 1.0));
        assert!(s.iter().all(|g| g.y0 > 0.3 && g.y1 < 0.7 && g.y1 > g.y0));
    }
    #[test]
    fn block_lower_half_is_bottom_half_rect() {
        let s = box_segments('\u{2584}').unwrap();
        assert_eq!(
            s,
            &[Segment {
                x0: 0.0,
                y0: 0.5,
                x1: 1.0,
                y1: 1.0,
                alpha: 1.0
            }]
        );
    }
}
