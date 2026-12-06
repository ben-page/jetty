//! Frame buffers and pure pixel diffing.

use std::time::Instant;

/// One captured frame, 4 bytes per pixel (`BGRx` or `RGBx`; only equality matters).
#[derive(Clone, Debug)]
pub struct Frame {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Bytes per row, including any padding.
    pub stride: u32,
    /// Pixel data, `stride * height` bytes.
    pub data: Vec<u8>,
    /// When the frame arrived in this process.
    pub captured_at: Instant,
}

impl Frame {
    /// The pixel bytes of row `y`, excluding stride padding.
    fn row(&self, y: u32) -> &[u8] {
        let start = y as usize * self.stride as usize;
        &self.data[start..start + self.width as usize * 4]
    }

    fn same_size(&self, other: &Frame) -> bool {
        self.width == other.width && self.height == other.height
    }
}

/// An axis-aligned pixel rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    /// Left edge.
    pub x: u32,
    /// Top edge.
    pub y: u32,
    /// Width in pixels.
    pub w: u32,
    /// Height in pixels.
    pub h: u32,
}

impl Region {
    /// Area in pixels.
    #[must_use]
    pub fn area(&self) -> u64 {
        u64::from(self.w) * u64::from(self.h)
    }

    /// True if the two rectangles share at least one pixel.
    #[must_use]
    pub fn overlaps(&self, other: &Region) -> bool {
        self.x < other.x + other.w
            && other.x < self.x + self.w
            && self.y < other.y + other.h
            && other.y < self.y + self.h
    }

    /// Smallest rectangle containing both.
    #[must_use]
    pub fn union(&self, other: &Region) -> Region {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = (self.x + self.w).max(other.x + other.w);
        let bottom = (self.y + self.h).max(other.y + other.h);
        Region {
            x,
            y,
            w: right - x,
            h: bottom - y,
        }
    }
}

/// Bounding box of pixels that differ; `None` if identical or sizes differ.
#[must_use]
pub fn diff_bbox(a: &Frame, b: &Frame) -> Option<Region> {
    if !a.same_size(b) {
        return None;
    }
    let mut bbox: Option<(u32, u32, u32, u32)> = None; // x0, y0, x1, y1 (inclusive)
    for y in 0..a.height {
        let (ra, rb) = (a.row(y), b.row(y));
        if ra == rb {
            continue;
        }
        let (pa, _) = ra.as_chunks::<4>();
        let (pb, _) = rb.as_chunks::<4>();
        let first = pa.iter().zip(pb).position(|(p, q)| p != q);
        let last = pa.iter().zip(pb).rposition(|(p, q)| p != q);
        if let (Some(f), Some(l)) = (first, last) {
            let (f, l) = (u32::try_from(f).ok()?, u32::try_from(l).ok()?);
            bbox = Some(match bbox {
                None => (f, y, l, y),
                Some((x0, y0, x1, _)) => (x0.min(f), y0, x1.max(l), y),
            });
        }
    }
    bbox.map(|(x0, y0, x1, y1)| Region {
        x: x0,
        y: y0,
        w: x1 - x0 + 1,
        h: y1 - y0 + 1,
    })
}

/// True if any pixel inside `r` differs (sizes must match, else true).
///
/// `r` is clamped to the frame bounds.
#[must_use]
pub fn region_differs(a: &Frame, b: &Frame, r: Region) -> bool {
    if !a.same_size(b) {
        return true;
    }
    let x0 = r.x.min(a.width) as usize * 4;
    let x1 = r.x.saturating_add(r.w).min(a.width) as usize * 4;
    let y1 = r.y.saturating_add(r.h).min(a.height);
    (r.y.min(a.height)..y1).any(|y| a.row(y)[x0..x1] != b.row(y)[x0..x1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn frame(w: u32, h: u32, stride: u32, fill: u8) -> Frame {
        Frame {
            width: w,
            height: h,
            stride,
            data: vec![fill; (stride * h) as usize],
            captured_at: Instant::now(),
        }
    }

    fn set_px(frame: &mut Frame, x: u32, y: u32, value: u8) {
        let i = (y * frame.stride + x * 4) as usize;
        frame.data[i..i + 4].fill(value);
    }

    #[test]
    fn identical_frames_have_no_diff() {
        let a = frame(16, 16, 64, 0);
        let b = frame(16, 16, 64, 0);
        assert_eq!(diff_bbox(&a, &b), None);
    }

    #[test]
    fn single_pixel_change_gives_1x1_box() {
        let a = frame(16, 16, 64, 0);
        let mut b = frame(16, 16, 64, 0);
        set_px(&mut b, 5, 7, 9);
        assert_eq!(
            diff_bbox(&a, &b),
            Some(Region {
                x: 5,
                y: 7,
                w: 1,
                h: 1
            })
        );
    }

    #[test]
    fn two_changes_give_enclosing_box() {
        let a = frame(16, 16, 64, 0);
        let mut b = frame(16, 16, 64, 0);
        set_px(&mut b, 2, 3, 9);
        set_px(&mut b, 10, 4, 9);
        assert_eq!(
            diff_bbox(&a, &b),
            Some(Region {
                x: 2,
                y: 3,
                w: 9,
                h: 2
            })
        );
    }

    #[test]
    fn diff_respects_stride_padding() {
        let a = frame(4, 4, 32, 0);
        let mut b = frame(4, 4, 32, 0);
        // Padding bytes (x >= 4 pixels) in row 1.
        let i = (32 + 16) as usize;
        b.data[i..i + 16].fill(7);
        assert_eq!(diff_bbox(&a, &b), None);
        set_px(&mut b, 3, 1, 9);
        assert_eq!(
            diff_bbox(&a, &b),
            Some(Region {
                x: 3,
                y: 1,
                w: 1,
                h: 1
            })
        );
    }

    #[test]
    fn region_differs_only_inside_region() {
        let a = frame(16, 16, 64, 0);
        let mut b = frame(16, 16, 64, 0);
        set_px(&mut b, 0, 0, 9);
        assert!(!region_differs(
            &a,
            &b,
            Region {
                x: 5,
                y: 5,
                w: 2,
                h: 2
            }
        ));
        assert!(region_differs(
            &a,
            &b,
            Region {
                x: 0,
                y: 0,
                w: 1,
                h: 1
            }
        ));
    }

    #[test]
    fn size_mismatch_is_treated_as_change() {
        let a = frame(16, 16, 64, 0);
        let b = frame(8, 16, 32, 0);
        assert_eq!(diff_bbox(&a, &b), None);
        assert!(region_differs(
            &a,
            &b,
            Region {
                x: 0,
                y: 0,
                w: 1,
                h: 1
            }
        ));
    }

    #[test]
    fn region_overlap_and_union() {
        let a = Region {
            x: 0,
            y: 0,
            w: 4,
            h: 4,
        };
        let b = Region {
            x: 3,
            y: 3,
            w: 4,
            h: 4,
        };
        let c = Region {
            x: 4,
            y: 0,
            w: 2,
            h: 2,
        };
        assert!(a.overlaps(&b));
        assert!(!a.overlaps(&c));
        assert_eq!(
            a.union(&b),
            Region {
                x: 0,
                y: 0,
                w: 7,
                h: 7
            }
        );
        assert_eq!(a.area(), 16);
    }
}
