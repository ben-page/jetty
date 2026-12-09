//! The per-terminal cell grid the app mutates, and the pure instance building that turns it
//! into GPU quads.
//!
//! Each cell owns [`SLOTS_PER_CELL`] consecutive instances: `[bg, g0..g3, underline, strike]`
//! (`g*` carry the glyph or up to four box/block segments). Unused slots are zero-size quads, so
//! a dirty row is one contiguous buffer write.

use crate::atlas::{Atlas, CellMetrics, GlyphInfo};
use crate::boxdraw::box_segments;
use crate::color::{Palette, mix};
use crate::ligature::{JoinedRun, LigaturePlanner, MAX_LIGATURE_RUN, run_text};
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
    /// The ligature planner while `[font] ligatures` is on; `None` draws every cell alone.
    pub ligatures: Option<&'a mut LigaturePlanner>,
}

/// What a cell's glyph slots draw.
#[derive(Clone, Copy)]
enum CellGlyph {
    /// The cell's own text (or box segments), as without ligatures.
    Own,
    /// The last cell of a joined run: the run's text as one glyph, placed from the run's first
    /// cell and clipped to the run. It sits in the last cell's slot so that every background
    /// of the run (drawn in buffer order, opaque) comes before it.
    Run(JoinedRun),
    /// Any other cell of a joined run: no glyph (the run's last cell draws it).
    Covered,
}

/// Which cells of a row draw their own glyph. Monomorphized, so [`PerCell`] compiles to
/// today's per-cell path with no ligature check.
trait GlyphPlan {
    fn at(&mut self, col: usize) -> CellGlyph;
}

/// Ligatures off: every cell draws its own glyph.
struct PerCell;

impl GlyphPlan for PerCell {
    #[inline]
    fn at(&mut self, _col: usize) -> CellGlyph {
        CellGlyph::Own
    }
}

/// Ligatures on: the joined runs of the row, in column order, asked in increasing columns.
struct Joined<'r> {
    runs: &'r [JoinedRun],
    next: usize,
}

impl GlyphPlan for Joined<'_> {
    fn at(&mut self, col: usize) -> CellGlyph {
        while let Some(run) = self.runs.get(self.next) {
            let first = usize::from(run.first);
            if col >= first + usize::from(run.len) {
                self.next += 1;
            } else if col < first {
                return CellGlyph::Own;
            } else if col + 1 == first + usize::from(run.len) {
                return CellGlyph::Run(*run);
            } else {
                return CellGlyph::Covered;
            }
        }
        CellGlyph::Own
    }
}

/// Appends exactly `cells.len() * SLOTS_PER_CELL` instances for one row. `selected` is the
/// selected column range `[c0, c1)` on this row; `search` the search highlights on it (the
/// selection is drawn over them). With ligatures on, a joined run draws one glyph from its
/// first cell's origin, in its last cell's slot; with them off this is one branch per row and
/// no planner call.
pub(crate) fn build_row(
    ctx: &mut RowCtx<'_>,
    cells: &[DecodedCell],
    row: u16,
    selected: Option<(u16, u16)>,
    search: RowSearch<'_>,
    out: &mut Vec<Instance>,
) {
    if let Some(planner) = ctx.ligatures.as_deref_mut() {
        let runs = planner.plan(cells, ctx.palette, &mut *ctx.atlas);
        let plan = Joined { runs, next: 0 };
        build_cells(
            ctx.atlas,
            ctx.palette,
            cells,
            row,
            selected,
            search,
            plan,
            out,
        );
    } else {
        build_cells(
            ctx.atlas,
            ctx.palette,
            cells,
            row,
            selected,
            search,
            PerCell,
            out,
        );
    }
}

/// The glyph quad for `g` drawn at the cell origin `(x, y)` over `span` cells, clipped to them;
/// `None` if nothing is left.
fn glyph_instance(
    g: GlyphInfo,
    x: f32,
    y: f32,
    span: u8,
    m: &CellMetrics,
    color: [u8; 4],
) -> Option<Instance> {
    let width = m.w * f32::from(span);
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
    let (pos, size, uv) = clip_quad(pos, size, uv, [x, y], [m.w, m.h], span)?;
    Some(Instance {
        pos,
        size,
        uv,
        color,
        kind,
    })
}

#[allow(clippy::too_many_arguments)] // `build_row`'s inputs, split for monomorphization
fn build_cells<P: GlyphPlan>(
    atlas: &mut Atlas,
    palette: &Palette,
    cells: &[DecodedCell],
    row: u16,
    selected: Option<(u16, u16)>,
    search: RowSearch<'_>,
    mut plan: P,
    out: &mut Vec<Instance>,
) {
    let m: CellMetrics = atlas.metrics;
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
        let (fg, bg) = palette.resolve(&cell.style);
        let bg = cell_bg(bg, col, selected, search, palette);
        let slots = &mut out[start..start + SLOTS_PER_CELL];
        if bg != palette.background {
            slots[0] = fill(x, y, width, m.h, premul(bg, 1.0));
        }
        if cell.style.flags & flags::HIDDEN != 0 {
            continue;
        }
        let fg_px = premul(fg, 1.0);
        let bold = cell.style.flags & flags::BOLD != 0;
        let italic = cell.style.flags & flags::ITALIC != 0;
        match plan.at(c) {
            CellGlyph::Own => {
                let mut chars = cell.text.chars();
                let single = chars.next().filter(|_| chars.next().is_none());
                if let Some(segs) = single.and_then(box_segments) {
                    for (slot, s) in slots[1..=GLYPH_SLOTS].iter_mut().zip(segs) {
                        if let Some([sx, sy, sw, sh]) = s.to_px([x, y], width, m.h) {
                            *slot = fill(sx, sy, sw, sh, premul(fg, s.alpha));
                        }
                    }
                } else if let Some(inst) = atlas
                    .glyph(&cell.text, bold, italic)
                    .and_then(|g| glyph_instance(g, x, y, span, &m, fg_px))
                {
                    slots[1] = inst;
                }
            }
            CellGlyph::Run(run) => {
                let mut buf = [0; MAX_LIGATURE_RUN];
                let first = usize::from(run.first);
                let x0 = f32::from(run.first) * m.w;
                if let Some(inst) = cells
                    .get(first..=c)
                    .and_then(|run_cells| run_text(run_cells, &mut buf))
                    .and_then(|text| atlas.glyph(text, bold, italic))
                    .and_then(|g| glyph_instance(g, x0, y, run.len, &m, fg_px))
                {
                    slots[1] = inst;
                }
            }
            CellGlyph::Covered => {}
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
    use crate::ligature::RunShaper;
    use jetty_protocol::{Color, Style};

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

    /// An atlas on `DejaVu Sans Mono`, or `None` (reason printed) when it is not installed: the
    /// instance tests below pin glyph rects rasterized from it.
    fn dejavu_atlas() -> Option<Atlas> {
        let mut font = jetty_config::FontSettings::default();
        font.family = Some("DejaVu Sans Mono".to_owned());
        let atlas = Atlas::new(&font, "Noto Color Emoji", 1.0);
        if !atlas.has_family("DejaVu Sans Mono") {
            eprintln!("skipped: font family \"DejaVu Sans Mono\" is not installed");
            return None;
        }
        Some(atlas)
    }

    fn styled(text: &str, fg: Color, bg: Color, flags: u16) -> DecodedCell {
        let mut style = Style::default();
        style.fg = fg;
        style.bg = bg;
        style.flags = flags;
        DecodedCell {
            text: text.to_owned(),
            style,
            wide_spacer: false,
        }
    }

    /// Letters, an arrow, underline, italic, strike, box drawing, a colored blank, a hidden
    /// cell, a wide cell and its spacer, and punctuation at the end.
    fn mixed_row() -> Vec<DecodedCell> {
        let d = Color::Default;
        let mut spacer = styled("", d, d, 0);
        spacer.wide_spacer = true;
        vec![
            styled("a", Color::Indexed(1), d, flags::BOLD),
            styled("-", d, d, 0),
            styled(">", d, d, 0),
            styled("b", d, d, flags::UNDERLINE),
            styled("=", d, d, flags::ITALIC),
            styled("=", d, d, flags::STRIKE),
            styled("\u{2500}", d, d, 0),
            styled(" ", d, Color::Rgb(0, 0, 200), 0),
            styled("x", d, d, flags::HIDDEN),
            styled("W", d, d, flags::WIDE),
            spacer,
            styled("!", d, d, 0),
        ]
    }

    /// The non-empty instances of `out`, one line each: slot index, then every field.
    fn dump(out: &[Instance]) -> String {
        use std::fmt::Write as _;
        let mut s = String::new();
        for (i, inst) in out.iter().enumerate() {
            if *inst != Instance::default() {
                let _ = writeln!(
                    s,
                    "{i} {:?} {:?} {:?} {:?} {}",
                    inst.pos, inst.size, inst.uv, inst.color, inst.kind
                );
            }
        }
        s
    }

    /// `mixed_row` as `build_row` drew it before ligatures existed (captured at 3bd04ec, row 1,
    /// columns 1..3 selected, no search), on `DejaVu Sans Mono` at 14 px with the `jetty-dark`
    /// scheme (named, so a change of the default scheme does not move it).
    const MIXED_ROW_BEFORE_LIGATURES: &str = concat!(
        "1 [0.0, 25.0] [8.0, 8.0] [1.0, 1.0, 9.0, 9.0] [204, 102, 102, 255] 1\n",
        "7 [9.0, 19.0] [9.0, 19.0] [0.0, 0.0, 0.0, 0.0] [42, 45, 48, 255] 0\n",
        "8 [11.0, 29.0] [4.0, 1.0] [10.0, 1.0, 14.0, 2.0] [216, 216, 216, 255] 1\n",
        "14 [18.0, 19.0] [9.0, 19.0] [0.0, 0.0, 0.0, 0.0] [42, 45, 48, 255] 0\n",
        "15 [18.0, 25.0] [8.0, 7.0] [15.0, 1.0, 23.0, 8.0] [216, 216, 216, 255] 1\n",
        "22 [28.0, 22.0] [7.0, 11.0] [24.0, 1.0, 31.0, 12.0] [216, 216, 216, 255] 1\n",
        "26 [27.0, 36.0] [9.0, 1.0] [0.0, 0.0, 0.0, 0.0] [216, 216, 216, 255] 0\n",
        "29 [36.0, 26.0] [8.0, 4.0] [32.0, 1.0, 40.0, 5.0] [216, 216, 216, 255] 1\n",
        "36 [45.0, 26.0] [8.0, 4.0] [41.0, 1.0, 49.0, 5.0] [216, 216, 216, 255] 1\n",
        "41 [45.0, 29.0] [9.0, 1.0] [0.0, 0.0, 0.0, 0.0] [216, 216, 216, 255] 0\n",
        "43 [54.0, 28.0] [9.0, 1.0] [0.0, 0.0, 0.0, 0.0] [216, 216, 216, 255] 0\n",
        "49 [63.0, 19.0] [9.0, 19.0] [0.0, 0.0, 0.0, 0.0] [0, 0, 200, 255] 0\n",
        "64 [81.0, 23.0] [9.0, 10.0] [50.0, 1.0, 59.0, 11.0] [216, 216, 216, 255] 1\n",
        "78 [102.0, 23.0] [2.0, 10.0] [60.0, 1.0, 62.0, 11.0] [216, 216, 216, 255] 1\n",
    );

    /// The scheme `MIXED_ROW_BEFORE_LIGATURES` was captured with.
    fn jetty_dark() -> jetty_config::ColorScheme {
        jetty_config::scheme("jetty-dark").expect("jetty-dark is a built-in scheme")
    }

    #[test]
    fn ligatures_off_builds_identical_instances() {
        let Some(mut atlas) = dejavu_atlas() else {
            return;
        };
        let palette = Palette::new(&jetty_dark());
        let cells = mixed_row();
        let mut out = Vec::new();
        let mut ctx = RowCtx {
            atlas: &mut atlas,
            palette: &palette,
            ligatures: None,
        };
        build_row(
            &mut ctx,
            &cells,
            1,
            Some((1, 3)),
            RowSearch::default(),
            &mut out,
        );
        assert_eq!(out.len(), cells.len() * SLOTS_PER_CELL);
        assert_eq!(dump(&out), MIXED_ROW_BEFORE_LIGATURES);
    }

    #[test]
    fn font_without_ligatures_draws_as_before() {
        // DejaVu Sans Mono joins none of the row's candidates (`->` here), so with ligatures on
        // the row draws exactly as with them off.
        let Some(mut atlas) = dejavu_atlas() else {
            return;
        };
        let palette = Palette::new(&jetty_dark());
        let cells = mixed_row();
        let mut planner = LigaturePlanner::new();
        let mut out = Vec::new();
        let mut ctx = RowCtx {
            atlas: &mut atlas,
            palette: &palette,
            ligatures: Some(&mut planner),
        };
        build_row(
            &mut ctx,
            &cells,
            1,
            Some((1, 3)),
            RowSearch::default(),
            &mut out,
        );
        assert_eq!(dump(&out), MIXED_ROW_BEFORE_LIGATURES);
    }

    /// Joins `->` only.
    struct JoinsArrow;
    impl RunShaper for JoinsArrow {
        fn joins(&mut self, text: &str, _bold: bool, _italic: bool) -> bool {
            text == "->"
        }
    }

    /// The quads in the glyph slots of `cell`.
    fn glyphs_in(out: &[Instance], cell: usize) -> usize {
        let base = cell * SLOTS_PER_CELL;
        out[base + 1..=base + GLYPH_SLOTS]
            .iter()
            .filter(|i| **i != Instance::default())
            .count()
    }

    #[test]
    fn joined_run_draws_once_and_covered_cells_keep_backgrounds() {
        let Some(mut atlas) = dejavu_atlas() else {
            return;
        };
        let palette = Palette::new(&jetty_config::ColorScheme::default());
        let d = Color::Default;
        let cells = vec![
            styled("a", d, d, 0),
            styled("-", d, d, flags::UNDERLINE),
            styled(">", d, d, flags::UNDERLINE | flags::STRIKE),
            styled("b", d, d, 0),
        ];
        // The planner learns from the fake font that `->` joins; `build_row` then hits that
        // cached answer and never asks the real atlas.
        let mut planner = LigaturePlanner::new();
        assert_eq!(
            planner.plan(&cells, &palette, &mut JoinsArrow),
            [JoinedRun { first: 1, len: 2 }]
        );
        let others = [(2, 3)];
        let search = RowSearch {
            current: None,
            others: &others,
        };
        let mut out = Vec::new();
        let mut ctx = RowCtx {
            atlas: &mut atlas,
            palette: &palette,
            ligatures: Some(&mut planner),
        };
        build_row(&mut ctx, &cells, 0, Some((1, 2)), search, &mut out);
        let m = atlas.metrics;
        assert_eq!(out.len(), cells.len() * SLOTS_PER_CELL, "layout unchanged");

        // Both cells of the run keep their own background: selected, then a search match.
        let selected = premul(
            mix(palette.background, palette.selection, SEL_NUM, SEL_DEN),
            1.0,
        );
        let matched = premul(
            mix(
                palette.background,
                palette.search_tint(),
                MATCH_NUM,
                MATCH_DEN,
            ),
            1.0,
        );
        assert_eq!(out[SLOTS_PER_CELL].color, selected);
        assert_eq!(out[2 * SLOTS_PER_CELL].color, matched);
        assert_eq!(out[2 * SLOTS_PER_CELL].pos, [2.0 * m.w, 0.0]);

        // One glyph for the run, in its last cell's slot (drawn after every background of the
        // run, which `paint` draws in buffer order), placed from the first cell and clipped to
        // the two cells; none in the first.
        assert_eq!(glyphs_in(&out, 1), 0, "no glyph drawn twice");
        assert_eq!(glyphs_in(&out, 2), 1);
        let glyph_at = (SLOTS_PER_CELL..3 * SLOTS_PER_CELL)
            .find(|&i| i % SLOTS_PER_CELL != 0 && out[i].kind != KIND_FILL)
            .expect("the run's glyph");
        for bg in [SLOTS_PER_CELL, 2 * SLOTS_PER_CELL] {
            assert_ne!(out[bg], Instance::default(), "the run's cells are tinted");
            assert!(
                glyph_at > bg,
                "the run's glyph (instance {glyph_at}) comes after its background {bg}"
            );
        }
        let g = out[glyph_at];
        assert_eq!(g.kind, KIND_MASK);
        assert!(
            g.pos[0] >= m.w && g.pos[0] + g.size[0] <= 3.0 * m.w,
            "{g:?}"
        );
        assert!(g.size[0] > m.w, "the run's glyph spans both cells: {g:?}");
        // The letters around it draw as before.
        assert_eq!(glyphs_in(&out, 0), 1);
        assert_eq!(glyphs_in(&out, 3), 1);

        // The covered cell keeps its underline and strike; the first cell its underline.
        assert_ne!(out[SLOTS_PER_CELL + 5], Instance::default());
        assert_eq!(out[SLOTS_PER_CELL + 6], Instance::default());
        assert_ne!(out[2 * SLOTS_PER_CELL + 5], Instance::default());
        assert_ne!(out[2 * SLOTS_PER_CELL + 6], Instance::default());
        assert_eq!(out[2 * SLOTS_PER_CELL + 5].pos[0], 2.0 * m.w);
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
