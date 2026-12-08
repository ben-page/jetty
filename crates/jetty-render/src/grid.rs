//! The per-terminal cell grid the app mutates, and the pure instance building that turns it
//! into GPU quads.
//!
//! Each cell owns [`SLOTS_PER_CELL`] consecutive instances: `[bg, g0..g3, underline, strike]`
//! (`g*` carry the glyph or up to four box/block segments). Unused slots are zero-size quads, so
//! a dirty row is one contiguous buffer write.

use crate::atlas::{Atlas, CellMetrics};
use crate::boxdraw::box_segments;
use crate::color::{Palette, mix};
use bytemuck::{Pod, Zeroable};
use jetty_config::{CursorStyle, Rgb};
use jetty_protocol::{CursorShape, CursorView, DecodedCell, flags};

/// Instances reserved per cell.
pub const SLOTS_PER_CELL: usize = 7;
const GLYPH_SLOTS: usize = 4;
/// Selection tint: `bg + (selection - bg) * 3/5`.
const SEL_NUM: u32 = 3;
const SEL_DEN: u32 = 5;
/// The other search matches' tint: `bg + (search_tint - bg) * 1/3` (the current match takes the
/// selection's 3/5).
const MATCH_NUM: u32 = 1;
const MATCH_DEN: u32 = 3;
/// Opacity of the block cursor overlay (premultiplied; the glyph below stays visible).
const CURSOR_BLOCK_ALPHA: f32 = 0.6;

pub(crate) const KIND_FILL: u32 = 0;
pub(crate) const KIND_MASK: u32 = 1;
pub(crate) const KIND_COLOR: u32 = 2;

/// One GPU quad. UVs are in texels of the atlas (the shader normalizes them), color is
/// premultiplied RGBA8.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable, Debug, PartialEq)]
pub(crate) struct Instance {
    pub pos: [f32; 2],
    pub size: [f32; 2],
    pub uv: [f32; 4],
    pub color: [u8; 4],
    pub kind: u32,
}

/// A selection in viewport cell coordinates, inclusive and ordered (`start` <= `end` in
/// reading order; for blocks only the column extremes matter).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelRange {
    /// `(row, col)` of the first selected cell.
    pub start: (u16, u16),
    /// `(row, col)` of the last selected cell.
    pub end: (u16, u16),
    /// Rectangular selection.
    pub block: bool,
}

impl SelRange {
    /// Selected columns `[c0, c1)` on `row` of a `cols`-wide grid, if any.
    #[must_use]
    pub fn cols_on_row(&self, row: u16, cols: u16) -> Option<(u16, u16)> {
        if row < self.start.0 || row > self.end.0 {
            return None;
        }
        let (c0, c1) = if self.block {
            let (a, b) = (self.start.1.min(self.end.1), self.start.1.max(self.end.1));
            (a, b.saturating_add(1))
        } else {
            (
                if row == self.start.0 { self.start.1 } else { 0 },
                if row == self.end.0 {
                    self.end.1.saturating_add(1)
                } else {
                    cols
                },
            )
        };
        let c1 = c1.min(cols);
        (c0 < c1).then_some((c0, c1))
    }
}

/// The visible cells of one terminal.
///
/// Ownership: the app owns it and mutates it in place when a terminal update arrives (rewrite
/// `cells`, push the changed rows into `dirty_rows`); the renderer only reads it in
/// [`GridRenderer::prepare`](crate::pipeline::GridRenderer::prepare), which drains `dirty_rows`.
/// It is never cloned per frame.
#[derive(Clone, Debug, Default)]
pub struct GridView {
    /// Columns.
    pub cols: u16,
    /// Rows.
    pub rows: u16,
    /// `rows * cols` cells, row-major, wide spacers included.
    pub cells: Vec<DecodedCell>,
    /// Cursor.
    pub cursor: CursorView,
    /// Rows changed since the last `prepare` (any order, duplicates allowed).
    pub dirty_rows: Vec<u16>,
    /// Current selection, if any. Changing it needs no dirty-row bookkeeping.
    pub selection: Option<SelRange>,
    /// The search bar's current match, if visible. Changing it needs no dirty-row bookkeeping.
    pub search_current: Option<SelRange>,
    /// The other search matches visible (reused: the app clears and refills it). Changing them
    /// needs no dirty-row bookkeeping.
    pub search_matches: Vec<SelRange>,
}

impl GridView {
    /// An all-blank grid with every row dirty.
    #[must_use]
    pub fn new(cols: u16, rows: u16) -> Self {
        let mut g = Self::default();
        g.resize(cols, rows);
        g
    }

    /// Resizes (blanking the cells) and marks every row dirty.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.cols = cols;
        self.rows = rows;
        self.cells.clear();
        self.cells.resize(
            usize::from(cols) * usize::from(rows),
            DecodedCell::default(),
        );
        self.dirty_rows.clear();
        self.dirty_rows.extend(0..rows);
    }

    /// The cells of row `r`; an empty slice if `r` is out of range or the grid is inconsistent
    /// (see [`is_consistent`](Self::is_consistent)). Never panics.
    #[must_use]
    pub fn row(&self, r: u16) -> &[DecodedCell] {
        let start = usize::from(r) * usize::from(self.cols);
        self.cells
            .get(start..start + usize::from(self.cols))
            .unwrap_or(&[])
    }

    /// True when `cells.len() == cols * rows`. The fields are public so the app can fill them
    /// directly; the renderer draws nothing for an inconsistent grid instead of panicking.
    #[must_use]
    pub fn is_consistent(&self) -> bool {
        self.cells.len() == usize::from(self.cols) * usize::from(self.rows)
    }
}

/// Clips a textured quad (pos/size in px, `uv` in texels) to `span` cells starting at the cell
/// at `origin` with size `cell`. Returns `None` if nothing is left.
#[must_use]
pub fn clip_quad(
    pos: [f32; 2],
    size: [f32; 2],
    uv: [f32; 4],
    origin: [f32; 2],
    cell: [f32; 2],
    span: u8,
) -> Option<([f32; 2], [f32; 2], [f32; 4])> {
    let lo = origin;
    let hi = [origin[0] + cell[0] * f32::from(span), origin[1] + cell[1]];
    let x0 = pos[0].max(lo[0]);
    let y0 = pos[1].max(lo[1]);
    let x1 = (pos[0] + size[0]).min(hi[0]);
    let y1 = (pos[1] + size[1]).min(hi[1]);
    if x1 <= x0 || y1 <= y0 || size[0] <= 0.0 || size[1] <= 0.0 {
        return None;
    }
    let (du, dv) = (uv[2] - uv[0], uv[3] - uv[1]);
    let u = |x: f32| uv[0] + (x - pos[0]) / size[0] * du;
    let v = |y: f32| uv[1] + (y - pos[1]) / size[1] * dv;
    Some(([x0, y0], [x1 - x0, y1 - y0], [u(x0), v(y0), u(x1), v(y1)]))
}

/// Premultiplied RGBA8 for `c` at opacity `alpha`.
pub(crate) fn premul(c: Rgb, alpha: f32) -> [u8; 4] {
    let p = |v: u8| (f32::from(v) * alpha).round() as u8;
    [p(c.0), p(c.1), p(c.2), (alpha * 255.0).round() as u8]
}

fn fill(x: f32, y: f32, w: f32, h: f32, color: [u8; 4]) -> Instance {
    Instance {
        pos: [x, y],
        size: [w, h],
        uv: [0.0; 4],
        color,
        kind: KIND_FILL,
    }
}

/// The search highlights on one row, as column ranges `[c0, c1)`: the current match's and the
/// other matches'. Empty while the search bar is closed.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RowSearch<'a> {
    pub current: Option<(u16, u16)>,
    pub others: &'a [(u16, u16)],
}

impl RowSearch<'_> {
    fn is_empty(&self) -> bool {
        self.current.is_none() && self.others.is_empty()
    }
}

/// The background of the cell at `col` under the search highlights: the current match tinted
/// like a selection, the other matches lighter; `bg` elsewhere.
fn search_bg(bg: Rgb, col: u16, search: &RowSearch<'_>, palette: &Palette) -> Rgb {
    let inside = |&(a, b): &(u16, u16)| col >= a && col < b;
    if search.current.as_ref().is_some_and(inside) {
        mix(bg, palette.search_tint(), SEL_NUM, SEL_DEN)
    } else if search.others.iter().any(inside) {
        mix(bg, palette.search_tint(), MATCH_NUM, MATCH_DEN)
    } else {
        bg
    }
}

/// A cell's background after the selection and the search highlights (`None` while the search
/// bar shows nothing on this row): the selection wins.
fn cell_bg(
    bg: Rgb,
    col: u16,
    selected: Option<(u16, u16)>,
    search: Option<&RowSearch<'_>>,
    palette: &Palette,
) -> Rgb {
    if selected.is_some_and(|(a, b)| col >= a && col < b) {
        mix(bg, palette.selection, SEL_NUM, SEL_DEN)
    } else if let Some(search) = search {
        search_bg(bg, col, search, palette)
    } else {
        bg
    }
}

/// Shared inputs for building rows.
pub(crate) struct RowCtx<'a> {
    pub atlas: &'a mut Atlas,
    pub palette: &'a Palette,
}

/// Appends exactly `cells.len() * SLOTS_PER_CELL` instances for one row. `selected` is the
/// selected column range `[c0, c1)` on this row; `search` the search highlights on it (the
/// selection is drawn over them).
pub(crate) fn build_row(
    ctx: &mut RowCtx<'_>,
    cells: &[DecodedCell],
    row: u16,
    selected: Option<(u16, u16)>,
    search: RowSearch<'_>,
    out: &mut Vec<Instance>,
) {
    let m: CellMetrics = ctx.atlas.metrics;
    let y = f32::from(row) * m.h;
    let search = (!search.is_empty()).then_some(&search);
    for (c, cell) in cells.iter().enumerate() {
        let start = out.len();
        out.resize(start + SLOTS_PER_CELL, Instance::default());
        if cell.wide_spacer {
            continue;
        }
        let col = c as u16;
        let x = c as f32 * m.w;
        let span: u8 = if cell.style.flags & flags::WIDE != 0 {
            2
        } else {
            1
        };
        let width = m.w * f32::from(span);
        let (fg, bg) = ctx.palette.resolve(&cell.style);
        let bg = cell_bg(bg, col, selected, search, ctx.palette);
        let slots = &mut out[start..start + SLOTS_PER_CELL];
        if bg != ctx.palette.background {
            slots[0] = fill(x, y, width, m.h, premul(bg, 1.0));
        }
        if cell.style.flags & flags::HIDDEN != 0 {
            continue;
        }
        let fg_px = premul(fg, 1.0);
        let mut chars = cell.text.chars();
        let single = chars.next().filter(|_| chars.next().is_none());
        if let Some(segs) = single.and_then(box_segments) {
            for (slot, s) in slots[1..=GLYPH_SLOTS].iter_mut().zip(segs) {
                if let Some([sx, sy, sw, sh]) = s.to_px([x, y], width, m.h) {
                    *slot = fill(sx, sy, sw, sh, premul(fg, s.alpha));
                }
            }
        } else if let Some(g) = ctx.atlas.glyph(
            &cell.text,
            cell.style.flags & flags::BOLD != 0,
            cell.style.flags & flags::ITALIC != 0,
        ) {
            let (w, h) = (g.src.w as f32, g.src.h as f32);
            let uv = [
                g.src.x as f32,
                g.src.y as f32,
                (g.src.x + g.src.w) as f32,
                (g.src.y + g.src.h) as f32,
            ];
            let (pos, size, kind) = if g.color {
                // Color glyphs (emoji) scale down to fit the cell span, centered.
                let s = (width / w).min(m.h / h).min(1.0);
                let size = [w * s, h * s];
                (
                    [x + (width - size[0]) / 2.0, y + (m.h - size[1]) / 2.0],
                    size,
                    KIND_COLOR,
                )
            } else {
                ([x + g.offset[0], y + g.offset[1]], [w, h], KIND_MASK)
            };
            if let Some((p, s, uv)) = clip_quad(pos, size, uv, [x, y], [m.w, m.h], span) {
                slots[1] = Instance {
                    pos: p,
                    size: s,
                    uv,
                    color: fg_px,
                    kind,
                };
            }
        }
        if cell.style.flags & flags::UNDERLINE != 0 {
            slots[5] = fill(x, y + m.underline_y, width, m.line_th, fg_px);
        }
        if cell.style.flags & flags::STRIKE != 0 {
            slots[6] = fill(x, y + m.strike_y, width, m.line_th, fg_px);
        }
    }
}

/// The wire shape a configured cursor style draws as.
pub(crate) fn cursor_shape_of(style: CursorStyle) -> CursorShape {
    match style {
        CursorStyle::Beam => CursorShape::Beam,
        CursorStyle::Underline => CursorShape::Underline,
        // `Block`, and any style a newer config adds before the renderer learns it.
        _ => CursorShape::Block,
    }
}

/// The cursor quad (zero-size when hidden or outside the grid). A cursor whose shape is
/// [`CursorShape::Unset`] (the program chose none) is drawn as `default_shape`, the configured
/// style.
pub(crate) fn cursor_instance(
    cursor: CursorView,
    default_shape: CursorShape,
    grid_cols: u16,
    grid_rows: u16,
    wide: bool,
    m: &CellMetrics,
    palette: &Palette,
) -> Instance {
    if !cursor.visible || cursor.col >= grid_cols || cursor.row >= grid_rows {
        return Instance::default();
    }
    let (x, y) = (f32::from(cursor.col) * m.w, f32::from(cursor.row) * m.h);
    let w = if wide { m.w * 2.0 } else { m.w };
    let shape = match cursor.shape {
        CursorShape::Unset => default_shape,
        shape => shape,
    };
    match shape {
        CursorShape::Beam => {
            let t = (m.w / 8.0).round().max(m.line_th);
            fill(x, y, t, m.h, premul(palette.cursor, 1.0))
        }
        CursorShape::Underline => {
            let t = m.line_th.max(1.0);
            fill(x, y + m.h - t, w, t, premul(palette.cursor, 1.0))
        }
        _ => fill(x, y, w, m.h, premul(palette.cursor, CURSOR_BLOCK_ALPHA)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics() -> CellMetrics {
        CellMetrics {
            w: 16.0,
            h: 32.0,
            line_th: 2.0,
            underline_y: 28.0,
            strike_y: 16.0,
        }
    }

    fn cursor(shape: CursorShape) -> CursorView {
        let mut c = CursorView::default();
        c.row = 1;
        c.col = 2;
        c.visible = true;
        c.shape = shape;
        c
    }

    fn draw(shape: CursorShape, default_shape: CursorShape) -> Instance {
        let palette = Palette::new(&jetty_config::ColorScheme::default());
        cursor_instance(
            cursor(shape),
            default_shape,
            10,
            5,
            false,
            &metrics(),
            &palette,
        )
    }

    #[test]
    fn unset_cursor_uses_the_configured_style() {
        let beam = draw(CursorShape::Beam, CursorShape::Block);
        assert_eq!(beam.size, [2.0, 32.0], "a 2 px bar the cell's height");
        assert_eq!(draw(CursorShape::Unset, CursorShape::Beam), beam);
        let underline = draw(CursorShape::Underline, CursorShape::Block);
        assert_eq!(underline.size, [16.0, 2.0]);
        assert_eq!(draw(CursorShape::Unset, CursorShape::Underline), underline);
        let block = draw(CursorShape::Block, CursorShape::Block);
        assert_eq!(block.size, [16.0, 32.0]);
        assert_eq!(draw(CursorShape::Unset, CursorShape::Block), block);
        // The program's own choice wins over the setting.
        assert_eq!(draw(CursorShape::Block, CursorShape::Beam), block);
        assert_eq!(draw(CursorShape::Beam, CursorShape::Underline), beam);
        assert_eq!(beam.pos, [32.0, 32.0]);
    }

    #[test]
    fn configured_styles_map_to_their_shapes() {
        assert_eq!(cursor_shape_of(CursorStyle::Block), CursorShape::Block);
        assert_eq!(cursor_shape_of(CursorStyle::Beam), CursorShape::Beam);
        assert_eq!(
            cursor_shape_of(CursorStyle::Underline),
            CursorShape::Underline
        );
    }

    #[test]
    fn hidden_cursor_draws_nothing_whatever_the_style() {
        let palette = Palette::new(&jetty_config::ColorScheme::default());
        let mut c = cursor(CursorShape::Unset);
        c.visible = false;
        let inst = cursor_instance(c, CursorShape::Beam, 10, 5, false, &metrics(), &palette);
        assert_eq!(inst, Instance::default());
    }

    #[test]
    fn mismatched_grid_does_not_panic() {
        let mut g = GridView::new(4, 3);
        assert!(g.is_consistent());
        assert_eq!(g.row(2).len(), 4);
        assert_eq!(g.row(3).len(), 0, "row out of range");
        g.cells.truncate(5);
        assert!(!g.is_consistent());
        assert_eq!(g.row(0).len(), 4);
        assert_eq!(g.row(1).len() + g.row(2).len(), 0);
        g.cells.clear();
        assert_eq!(g.row(0).len(), 0);
    }

    #[test]
    fn search_tints_and_selection_wins() {
        let palette = Palette::new(&jetty_config::ColorScheme::default());
        let bg = palette.background;
        let others = [(0, 2), (6, 8)];
        let search = RowSearch {
            current: Some((3, 5)),
            others: &others,
        };
        let tint = palette.search_tint();
        let current = search_bg(bg, 3, &search, &palette);
        let other = search_bg(bg, 7, &search, &palette);
        assert_eq!(current, mix(bg, tint, 3, 5));
        assert_eq!(other, mix(bg, tint, 1, 3));
        assert_ne!(current, other);
        assert_eq!(search_bg(bg, 5, &search, &palette), bg, "between matches");
        // The current match wins where it overlaps another.
        let overlap = RowSearch {
            current: Some((0, 1)),
            others: &others,
        };
        assert_eq!(search_bg(bg, 0, &overlap, &palette), current);
        // The selection is drawn over both, as before.
        let selected = cell_bg(bg, 3, Some((3, 4)), Some(&search), &palette);
        assert_eq!(selected, mix(bg, palette.selection, SEL_NUM, SEL_DEN));
        assert_eq!(cell_bg(bg, 3, None, Some(&search), &palette), current);
        assert_eq!(cell_bg(bg, 3, None, None, &palette), bg);
        assert!(RowSearch::default().is_empty());
    }

    #[test]
    fn selection_spans_per_row() {
        let lin = SelRange {
            start: (1, 5),
            end: (3, 2),
            block: false,
        };
        assert_eq!(lin.cols_on_row(0, 10), None);
        assert_eq!(lin.cols_on_row(1, 10), Some((5, 10)));
        assert_eq!(lin.cols_on_row(2, 10), Some((0, 10)));
        assert_eq!(lin.cols_on_row(3, 10), Some((0, 3)));
        let blk = SelRange {
            start: (1, 5),
            end: (3, 2),
            block: true,
        };
        assert_eq!(blk.cols_on_row(2, 10), Some((2, 6)));
    }
    #[test]
    fn wide_glyph_clip_is_two_cells() {
        // 30px-wide glyph starting at the cell origin, cells are 10x20.
        let (p, s, uv) = clip_quad(
            [0.0, 0.0],
            [30.0, 20.0],
            [100.0, 0.0, 130.0, 20.0],
            [0.0, 0.0],
            [10.0, 20.0],
            2,
        )
        .unwrap();
        assert_eq!((p, s), ([0.0, 0.0], [20.0, 20.0]));
        assert_eq!(uv, [100.0, 0.0, 120.0, 20.0]);
        let (_, s1, uv1) = clip_quad(
            [0.0, 0.0],
            [30.0, 20.0],
            [100.0, 0.0, 130.0, 20.0],
            [0.0, 0.0],
            [10.0, 20.0],
            1,
        )
        .unwrap();
        assert_eq!(s1, [10.0, 20.0]);
        assert_eq!(uv1[2], 110.0);
        // Entirely outside the span: nothing drawn.
        assert!(
            clip_quad(
                [25.0, 0.0],
                [5.0, 5.0],
                [0.0; 4],
                [0.0, 0.0],
                [10.0, 20.0],
                2
            )
            .is_none()
        );
    }
}
