//! Shelf-packed RGBA sheet with dirty-rect tracking, growth and eviction: pure, no font types.

/// Initial atlas edge in texels.
pub const INITIAL_SIZE: u32 = 512;
/// Largest atlas edge in texels.
pub const MAX_SIZE: u32 = 4096;
const MAX_DIRTY_RECTS: usize = 32;

/// A texel rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    /// Left.
    pub x: u32,
    /// Top.
    pub y: u32,
    /// Width.
    pub w: u32,
    /// Height.
    pub h: u32,
}

impl Rect {
    fn union(self, o: Rect) -> Rect {
        let (x0, y0) = (self.x.min(o.x), self.y.min(o.y));
        let (x1, y1) = (
            (self.x + self.w).max(o.x + o.w),
            (self.y + self.h).max(o.y + o.h),
        );
        Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }
}

/// Shelf-packed RGBA8 sheet with dirty-rect tracking.
pub struct Sheet {
    /// Current edge length in texels.
    pub size: u32,
    max: u32,
    pixels: Vec<u8>,
    pen: (u32, u32),
    row_h: u32,
    dirty: Vec<Rect>,
    resized: bool,
}

impl Sheet {
    /// A sheet of `initial` texels per edge that may grow to `max`.
    #[must_use]
    pub fn with_limits(initial: u32, max: u32) -> Self {
        Self {
            size: initial,
            max,
            pixels: vec![0; (initial * initial * 4) as usize],
            pen: (1, 1),
            row_h: 0,
            dirty: Vec::new(),
            resized: true,
        }
    }

    /// Reserves a `w` x `h` rect (1 texel gutter), growing the sheet if needed. `None` when it
    /// does not fit even at the maximum size: the caller should [`evict`](Self::evict).
    pub fn alloc(&mut self, w: u32, h: u32) -> Option<Rect> {
        loop {
            if let Some(r) = self.try_alloc(w, h) {
                return Some(r);
            }
            if self.size >= self.max {
                return None;
            }
            self.grow();
        }
    }

    fn try_alloc(&mut self, w: u32, h: u32) -> Option<Rect> {
        if w + 2 > self.size || h + 2 > self.size {
            return None;
        }
        let (mut x, mut y) = self.pen;
        let mut row_h = self.row_h;
        if x + w + 1 > self.size {
            x = 1;
            y += row_h + 1;
            row_h = 0;
        }
        if y + h + 1 > self.size {
            return None;
        }
        self.pen = (x + w + 1, y);
        self.row_h = row_h.max(h);
        Some(Rect { x, y, w, h })
    }

    fn grow(&mut self) {
        let new = (self.size * 2).min(self.max);
        let (old, newu) = (self.size as usize, new as usize);
        let mut pixels = vec![0; newu * newu * 4];
        for row in 0..old {
            pixels[row * newu * 4..row * newu * 4 + old * 4]
                .copy_from_slice(&self.pixels[row * old * 4..(row + 1) * old * 4]);
        }
        self.pixels = pixels;
        self.size = new;
        self.resized = true;
        self.dirty.clear();
        self.dirty.push(self.full());
    }

    fn full(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            w: self.size,
            h: self.size,
        }
    }

    /// Copies tightly packed RGBA `px` (`r.w * r.h * 4` bytes) into `r` and marks it dirty.
    pub fn write(&mut self, r: Rect, px: &[u8]) {
        let stride = self.size as usize * 4;
        let row_bytes = r.w as usize * 4;
        for row in 0..r.h as usize {
            let dst = (r.y as usize + row) * stride + r.x as usize * 4;
            self.pixels[dst..dst + row_bytes]
                .copy_from_slice(&px[row * row_bytes..(row + 1) * row_bytes]);
        }
        if self.dirty.len() >= MAX_DIRTY_RECTS {
            let all = self.dirty.drain(..).fold(r, Rect::union);
            self.dirty.push(all);
        } else {
            self.dirty.push(r);
        }
    }

    /// One texel (test and debug helper).
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * self.size as usize + x as usize) * 4;
        [
            self.pixels[i],
            self.pixels[i + 1],
            self.pixels[i + 2],
            self.pixels[i + 3],
        ]
    }

    /// Texel data, row stride `size * 4`.
    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Moves the pending dirty rects into `out`.
    pub fn take_dirty(&mut self, out: &mut Vec<Rect>) {
        out.append(&mut self.dirty);
    }

    /// True once after creation or growth: the GPU texture must be (re)created at `size`.
    pub fn take_resized(&mut self) -> bool {
        std::mem::take(&mut self.resized)
    }

    /// Clears all packing state and pixels (keeps the current size).
    pub fn evict(&mut self) {
        self.pixels.fill(0);
        self.pen = (1, 1);
        self.row_h = 0;
        self.dirty.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atlas_grows_when_full_and_marks_dirty_rect_only() {
        let mut s = Sheet::with_limits(16, 32);
        let mut dirty0 = Vec::new();
        s.take_dirty(&mut dirty0);
        let mut dirty = Vec::new();
        let a = s.alloc(10, 10).unwrap();
        s.write(a, &[255; 400]);
        s.take_dirty(&mut dirty);
        assert_eq!(dirty, vec![a]);
        dirty.clear();
        let b = s.alloc(10, 10).unwrap();
        assert_eq!(s.size, 32, "grew when the 16x16 sheet filled");
        s.take_dirty(&mut dirty);
        assert_eq!(
            dirty,
            vec![Rect {
                x: 0,
                y: 0,
                w: 32,
                h: 32
            }],
            "growth re-uploads everything"
        );
        dirty.clear();
        s.write(b, &[255; 400]);
        s.take_dirty(&mut dirty);
        assert_eq!(dirty, vec![b], "afterwards only the new glyph rect");
        assert_eq!(s.pixel(a.x, a.y), [255; 4], "old pixels survive growth");
        assert!(s.alloc(40, 40).is_none(), "cannot exceed the maximum");
        // fill up, then evict
        while s.alloc(10, 10).is_some() {}
        s.evict();
        assert!(s.alloc(10, 10).is_some());
    }
}
