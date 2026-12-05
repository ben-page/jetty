//! Glyph atlas: rasterizes glyphs with cosmic-text (system font fallback, color emoji) into one
//! RGBA texture. Mask glyphs store coverage in alpha; color glyphs store premultiplied RGBA.

use cosmic_text::{
    Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, SwashCache, SwashContent, Weight,
};
use std::collections::HashMap;

pub const ATLAS_SIZE: u32 = 2048;
/// Spike-only: hardcoded emoji font (v1 makes this a setting with platform defaults).
const EMOJI_FONT: &str = "Noto Color Emoji";

/// Rough Emoji_Presentation check (spike heuristic; v1 should use Unicode emoji properties).
fn is_emoji(ch: char) -> bool {
    matches!(ch as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF)
}

#[derive(Clone, Copy, Debug)]
pub struct AtlasGlyph {
    /// u0, v0, u1, v1 in [0, 1].
    pub uv: [f32; 4],
    /// Offset of the bitmap's top-left from the cell's top-left, in px.
    pub offset: [f32; 2],
    pub size: [f32; 2],
    pub color: bool,
}

pub struct Atlas {
    fonts: FontSystem,
    swash: SwashCache,
    scratch: Buffer,
    pub cell_w: f32,
    pub cell_h: f32,
    baseline: f32,
    glyphs: HashMap<(char, bool, bool), Option<AtlasGlyph>>,
    pub pixels: Vec<u8>,
    /// Set when `pixels` changed and must be re-uploaded.
    pub dirty: bool,
    pen: (u32, u32),
    row_h: u32,
}

impl Atlas {
    pub fn new(font_px: f32) -> Self {
        let mut fonts = FontSystem::new();
        let metrics = Metrics::new(font_px, (font_px * 1.3).ceil());
        let mut scratch = Buffer::new(&mut fonts, metrics);
        scratch.set_size(Some(font_px * 8.0), Some(metrics.line_height * 2.0));
        let mut atlas = Self {
            fonts,
            swash: SwashCache::new(),
            scratch,
            cell_w: font_px * 0.6,
            cell_h: metrics.line_height,
            baseline: font_px,
            glyphs: HashMap::new(),
            pixels: vec![0; (ATLAS_SIZE * ATLAS_SIZE * 4) as usize],
            dirty: true,
            pen: (1, 1),
            row_h: 0,
        };
        atlas.shape('M', false, false);
        if let Some(run) = atlas.scratch.layout_runs().next() {
            atlas.baseline = run.line_y;
            if let Some(g) = run.glyphs.first() {
                atlas.cell_w = g.w.ceil();
            }
        }
        atlas
    }

    fn shape(&mut self, ch: char, bold: bool, italic: bool) {
        // Prefer the color emoji font for emoji: many monospace fonts ship monochrome emoji
        // glyphs that would otherwise win the fallback.
        let family = if is_emoji(ch) {
            Family::Name(EMOJI_FONT)
        } else {
            Family::Monospace
        };
        let attrs = Attrs::new()
            .family(family)
            .weight(if bold { Weight::BOLD } else { Weight::NORMAL })
            .style(if italic { Style::Italic } else { Style::Normal });
        let mut tmp = [0u8; 4];
        self.scratch
            .set_text(ch.encode_utf8(&mut tmp), &attrs, Shaping::Advanced, None);
        self.scratch.shape_until_scroll(&mut self.fonts, false);
    }

    /// Glyph for `ch`, rasterizing it on first use. `None` for blank glyphs or a full atlas.
    pub fn get(&mut self, ch: char, bold: bool, italic: bool) -> Option<AtlasGlyph> {
        if let Some(g) = self.glyphs.get(&(ch, bold, italic)) {
            return *g;
        }
        let g = self.rasterize(ch, bold, italic);
        self.glyphs.insert((ch, bold, italic), g);
        g
    }

    fn rasterize(&mut self, ch: char, bold: bool, italic: bool) -> Option<AtlasGlyph> {
        if ch == ' ' || ch == '\0' {
            return None;
        }
        self.shape(ch, bold, italic);
        let physical = {
            let run = self.scratch.layout_runs().next()?;
            run.glyphs.first()?.physical((0.0, 0.0), 1.0)
        };
        let image = self
            .swash
            .get_image(&mut self.fonts, physical.cache_key)
            .clone()?;
        let (w, h) = (image.placement.width, image.placement.height);
        if w == 0 || h == 0 {
            return None;
        }
        let (x, y) = self.allocate(w, h)?;
        let color = matches!(image.content, SwashContent::Color);
        for row in 0..h {
            for col in 0..w {
                let dst = (((y + row) * ATLAS_SIZE + x + col) * 4) as usize;
                let px = match image.content {
                    SwashContent::Mask => [255, 255, 255, image.data[(row * w + col) as usize]],
                    SwashContent::SubpixelMask => {
                        let s = ((row * w + col) * 4) as usize;
                        let a = image.data[s..s + 3].iter().map(|&v| v as u16).sum::<u16>() / 3;
                        [255, 255, 255, a as u8]
                    }
                    SwashContent::Color => {
                        let s = ((row * w + col) * 4) as usize;
                        let a = image.data[s + 3] as u16;
                        let pm = |c: u8| ((c as u16 * a) / 255) as u8;
                        [
                            pm(image.data[s]),
                            pm(image.data[s + 1]),
                            pm(image.data[s + 2]),
                            a as u8,
                        ]
                    }
                };
                self.pixels[dst..dst + 4].copy_from_slice(&px);
            }
        }
        self.dirty = true;
        let s = ATLAS_SIZE as f32;
        Some(AtlasGlyph {
            uv: [
                x as f32 / s,
                y as f32 / s,
                (x + w) as f32 / s,
                (y + h) as f32 / s,
            ],
            offset: [
                (physical.x + image.placement.left) as f32,
                self.baseline + physical.y as f32 - image.placement.top as f32,
            ],
            size: [w as f32, h as f32],
            color,
        })
    }

    /// Shelf packing with a 1px gutter.
    fn allocate(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if self.pen.0 + w + 1 > ATLAS_SIZE {
            self.pen = (1, self.pen.1 + self.row_h + 1);
            self.row_h = 0;
        }
        if self.pen.1 + h + 1 > ATLAS_SIZE {
            return None;
        }
        let at = self.pen;
        self.pen.0 += w + 1;
        self.row_h = self.row_h.max(h);
        Some(at)
    }

    /// Shapes a whole row (ligatures on). Used only by `--shape-rows` to measure shaping cost.
    pub fn shape_row(&mut self, text: &str) -> usize {
        let attrs = Attrs::new().family(Family::Monospace);
        self.scratch.set_size(None, Some(self.cell_h * 2.0));
        self.scratch.set_text(text, &attrs, Shaping::Advanced, None);
        self.scratch.shape_until_scroll(&mut self.fonts, false);
        self.scratch.layout_runs().map(|r| r.glyphs.len()).sum()
    }
}
