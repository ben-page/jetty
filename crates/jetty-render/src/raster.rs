//! Turning shaped glyph images into one RGBA bitmap: collect the images of a shaped cell, find
//! their joint box, paint them into it.

use cosmic_text::{Buffer, FontSystem, SwashCache, SwashContent};

/// One shaped glyph image, placed in the cell's pixel space.
pub(crate) struct Part {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    content: SwashContent,
    data: Vec<u8>,
}

/// The joint box of some [`Part`]s: top-left and bottom-right, in px.
#[derive(Clone, Copy)]
pub(crate) struct Bounds {
    /// Left.
    pub x0: i32,
    /// Top.
    pub y0: i32,
    x1: i32,
    y1: i32,
}

impl Bounds {
    /// Width and height (wide enough that they cannot overflow).
    pub(crate) fn size(self) -> (i64, i64) {
        (
            i64::from(self.x1) - i64::from(self.x0),
            i64::from(self.y1) - i64::from(self.y0),
        )
    }
}

/// The images of the glyphs `scratch` holds, shaped; empty images are skipped.
pub(crate) fn collect_parts(
    scratch: &Buffer,
    swash: &mut SwashCache,
    fonts: &mut FontSystem,
) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    for run in scratch.layout_runs() {
        let base = run.line_y.round() as i32;
        for g in run.glyphs {
            let p = g.physical((0.0, 0.0), 1.0);
            let Some(img) = swash.get_image(fonts, p.cache_key).clone() else {
                continue;
            };
            if img.placement.width == 0 || img.placement.height == 0 {
                continue;
            }
            parts.push(Part {
                x: p.x + img.placement.left,
                y: base + p.y - img.placement.top,
                w: img.placement.width,
                h: img.placement.height,
                content: img.content,
                data: img.data,
            });
        }
    }
    parts
}

/// The box around all `parts`; `None` when there are none.
pub(crate) fn bounds(parts: &[Part]) -> Option<Bounds> {
    if parts.is_empty() {
        return None;
    }
    let x0 = parts.iter().map(|p| p.x).min().unwrap_or(0);
    let y0 = parts.iter().map(|p| p.y).min().unwrap_or(0);
    let x1 = parts
        .iter()
        .map(|p| p.x.saturating_add(p.w as i32))
        .max()
        .unwrap_or(0);
    let y1 = parts
        .iter()
        .map(|p| p.y.saturating_add(p.h as i32))
        .max()
        .unwrap_or(0);
    Some(Bounds { x0, y0, x1, y1 })
}

/// Paints `parts` into `out` as RGBA8 over `bounds` (which the caller has size-checked). Returns
/// whether the bitmap is a color one (premultiplied), else a white coverage mask; `None` when its
/// byte length overflows.
pub(crate) fn paint(parts: &[Part], bounds: Bounds, out: &mut Vec<u8>) -> Option<bool> {
    let (bw, bh) = bounds.size();
    let (w, h) = (bw as u32, bh as u32);
    let color = parts
        .iter()
        .any(|p| matches!(p.content, SwashContent::Color));
    out.clear();
    let len = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))?;
    out.resize(len, 0);
    for p in parts {
        paint_part(p, bounds, w, color, out);
    }
    Some(color)
}

/// Paints one part into the `w`-wide bitmap at `out`.
fn paint_part(p: &Part, bounds: Bounds, w: u32, color: bool, out: &mut [u8]) {
    for row in 0..p.h {
        for col in 0..p.w {
            let rgba = texel(p, row, col, color);
            let dst = ((((p.y - bounds.y0) as u32 + row) * w + (p.x - bounds.x0) as u32 + col) * 4)
                as usize;
            blend(&mut out[dst..dst + 4], rgba, color);
        }
    }
}

/// The RGBA of the part's texel at `row`, `col`.
fn texel(p: &Part, row: u32, col: u32, color: bool) -> [u8; 4] {
    let src = ((row * p.w + col) * 4) as usize;
    let a = match p.content {
        SwashContent::Mask => p.data[(row * p.w + col) as usize],
        SwashContent::SubpixelMask => {
            (p.data[src..src + 3]
                .iter()
                .map(|&v| u16::from(v))
                .sum::<u16>()
                / 3) as u8
        }
        SwashContent::Color => p.data[src + 3],
    };
    match p.content {
        SwashContent::Color => {
            let pm = |c: u8| ((u16::from(c) * u16::from(a)) / 255) as u8;
            [pm(p.data[src]), pm(p.data[src + 1]), pm(p.data[src + 2]), a]
        }
        _ if color => [a, a, a, a],
        _ => [255, 255, 255, a],
    }
}

/// Composites `rgba` onto the destination texel `d`: premultiplied "over" for a color bitmap,
/// else the larger coverage in white.
fn blend(d: &mut [u8], rgba: [u8; 4], color: bool) {
    if color {
        let inv = 255 - u16::from(rgba[3]);
        for k in 0..4 {
            d[k] = (u16::from(rgba[k]) + u16::from(d[k]) * inv / 255).min(255) as u8;
        }
    } else {
        d[3] = d[3].max(rgba[3]);
        d[0] = 255;
        d[1] = 255;
        d[2] = 255;
    }
}
