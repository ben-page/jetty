//! The per-terminal cell grid the app mutates, and the pure instance building that turns it
//! into GPU quads.
//!
//! Instances come in two layers, each with a fixed number of slots per cell: the background
//! layer (one fill per cell) and the foreground layer ([`FG_SLOTS_PER_CELL`] per cell:
//! `[g0..g3, underline, strike]`, where `g*` carry the glyph or up to four box/block segments).
//! Every background is drawn before every glyph, so a glyph whose ink leaves its cell (an italic
//! leaning past the right edge) shows over its neighbours' backgrounds. Unused slots are
//! zero-size quads, so a dirty row is one contiguous write per layer.

use crate::atlas::{Atlas, CellMetrics, GlyphInfo};
use crate::boxdraw::box_segments;
use crate::color::{Palette, cursor_color_over, mix};
use crate::ligature::{JoinedRun, LigaturePlanner, MAX_LIGATURE_RUN, run_text};
use bytemuck::{Pod, Zeroable};
use jetty_config::{CursorStyle, Rgb};
use jetty_protocol::{CursorShape, CursorView, DecodedCell, flags};

/// Instances reserved per cell, both layers together.
pub(crate) const SLOTS_PER_CELL: usize = 1 + FG_SLOTS_PER_CELL;
/// Foreground-layer instances per cell: [`GLYPH_SLOTS`] glyph slots, the underline, the strike.
pub(crate) const FG_SLOTS_PER_CELL: usize = GLYPH_SLOTS + 2;
const GLYPH_SLOTS: usize = 4;
const UNDERLINE_SLOT: usize = GLYPH_SLOTS;
const STRIKE_SLOT: usize = GLYPH_SLOTS + 1;
/// Selection tint: `bg + (selection - bg) * 3/5`.
const SEL_NUM: u32 = 3;
const SEL_DEN: u32 = 5;
/// The other search matches' tint: `bg + (search_tint - bg) * 1/3` (the current match takes the
/// selection's 3/5).
const MATCH_NUM: u32 = 1;
const MATCH_DEN: u32 = 3;
/// Opacity of the block cursor overlay (premultiplied; the glyph below stays visible). The
/// cursor's contrast check measures the colour blended at this opacity.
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

/// Instances reserved for the cursor: one quad for a solid shape, four edges for a hollow box.
pub(crate) const CURSOR_SLOTS: usize = 4;

/// Whether a pane has the keyboard, for how it is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaneFocus {
    /// It has the keyboard, or it is the only pane: drawn as is.
    #[default]
    Focused,
    /// Another pane has the keyboard: dimmed toward the background by the window's unfocused dim
    /// ([`RenderShared::set_unfocused_dim`](crate::pipeline::RenderShared::set_unfocused_dim)),
    /// with a hollow box for a cursor.
    Unfocused,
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

/// How the link under the pointer is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkLook {
    /// Under the pointer: an underline in a quiet colour.
    Hover,
    /// Under the pointer with Ctrl held: text and underline in the accent.
    Armed,
}

/// The visible cells of one terminal.
///
/// Ownership: the app owns it and mutates it in place when a terminal update arrives; the
/// renderer only reads it in [`RenderResources::prepare`](crate::RenderResources::prepare),
/// which drains the dirty rows. It is never cloned per frame.
///
/// The cells and the dirty rows are private. The one way to write a cell is
/// [`row_mut`](Self::row_mut), which marks its row dirty, so a written row is never missed.
/// A writer that copies whole rows every frame compares through [`row`](Self::row) first and
/// takes `row_mut` only for a row that differs, so an unchanged row stays clean.
#[derive(Clone, Debug, Default)]
pub struct GridView {
    cols: u16,
    rows: u16,
    /// `rows * cols` cells, row-major, wide spacers included.
    cells: Vec<DecodedCell>,
    /// Cursor.
    pub cursor: CursorView,
    /// Rows changed since the last `prepare`, each once.
    dirty_rows: Vec<u16>,
    /// `marked[r]` is true while row `r` is in `dirty_rows`; `rows` long, sized by `resize`.
    marked: Vec<bool>,
    /// Current selection, if any. Changing it needs no dirty-row bookkeeping.
    pub selection: Option<SelRange>,
    /// The search bar's current match, if visible. Changing it needs no dirty-row bookkeeping.
    pub search_current: Option<SelRange>,
    /// The other search matches visible (reused: the app clears and refills it). Changing them
    /// needs no dirty-row bookkeeping.
    pub search_matches: Vec<SelRange>,
    /// Whether the pane has the keyboard. Changing it needs no dirty-row bookkeeping.
    pub focus: PaneFocus,
    /// The link under the pointer: its visible cells and its look. Assign it only when the link or
    /// its look changes, so a frame copies nothing; changing it needs no dirty-row bookkeeping.
    pub link: Option<(Vec<SelRange>, LinkLook)>,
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
        self.marked.clear();
        self.marked.resize(usize::from(rows), true);
    }

    /// Columns.
    #[must_use]
    pub fn cols(&self) -> u16 {
        self.cols
    }

    /// Rows.
    #[must_use]
    pub fn rows(&self) -> u16 {
        self.rows
    }

    /// Every cell, row-major, wide spacers included. Reading marks nothing.
    #[must_use]
    pub fn cells(&self) -> &[DecodedCell] {
        &self.cells
    }

    /// The cells of row `r`; an empty slice if `r` is out of range or the grid is inconsistent
    /// (see [`is_consistent`](Self::is_consistent)). Marks nothing. Never panics.
    #[must_use]
    pub fn row(&self, r: u16) -> &[DecodedCell] {
        self.cells
            .get(self.span(r))
            .filter(|_| r < self.rows)
            .unwrap_or(&[])
    }

    /// The cells of row `r` to write, marking the row dirty (once, in constant time). An
    /// empty slice, marking nothing, if `r` is out of range or the grid is inconsistent. Never
    /// panics; allocates nothing (the list and the marks are sized by `resize`).
    pub fn row_mut(&mut self, r: u16) -> &mut [DecodedCell] {
        let span = self.span(r);
        let Some(row) = self.cells.get_mut(span).filter(|_| r < self.rows) else {
            return &mut [];
        };
        if let Some(m) = self.marked.get_mut(usize::from(r))
            && !std::mem::replace(m, true)
        {
            self.dirty_rows.push(r);
        }
        row
    }

    fn span(&self, r: u16) -> std::ops::Range<usize> {
        let start = usize::from(r) * usize::from(self.cols);
        start..start + usize::from(self.cols)
    }

    /// The rows marked since the last [`mark_clean`](Self::mark_clean) or draw, each once.
    #[must_use]
    pub fn dirty_rows(&self) -> &[u16] {
        &self.dirty_rows
    }

    /// Forgets the dirty rows: the grid counts as drawn.
    pub fn mark_clean(&mut self) {
        self.dirty_rows.clear();
        self.marked.fill(false);
    }

    /// Takes the dirty rows, leaving the grid clean (the renderer's read).
    pub(crate) fn drain_dirty(&mut self) -> std::vec::Drain<'_, u16> {
        self.marked.fill(false);
        self.dirty_rows.drain(..)
    }

    /// True when `cells.len() == cols * rows`. A grid is inconsistent only if its owner broke
    /// it (a test does); the renderer draws nothing for one instead of panicking.
    #[must_use]
    pub fn is_consistent(&self) -> bool {
        self.cells.len() == usize::from(self.cols) * usize::from(self.rows)
    }

    /// Test seam: the dirty list itself, to hold rows a writer never marks (duplicates, past the
    /// grid). It bypasses the per-row marks, so a row injected here may later be pushed again by
    /// `row_mut`; `mark_clean` and `drain_dirty` reset the marks regardless.
    #[cfg(test)]
    pub(crate) fn dirty_rows_for_test(&mut self) -> &mut Vec<u16> {
        &mut self.dirty_rows
    }

    /// Test seam: the cell vector itself, to make the grid inconsistent. Marks nothing.
    #[cfg(test)]
    pub(crate) fn cells_vec_for_test(&mut self) -> &mut Vec<DecodedCell> {
        &mut self.cells
    }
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

/// A background after the selection and the search highlights: the selection wins, then the
/// current match, then the other matches (`other` is asked only then).
fn tinted(
    bg: Rgb,
    col: u16,
    selected: Option<(u16, u16)>,
    current: Option<(u16, u16)>,
    other: impl FnOnce() -> bool,
    palette: &Palette,
) -> Rgb {
    let inside = |&(a, b): &(u16, u16)| col >= a && col < b;
    if selected.as_ref().is_some_and(inside) {
        mix(bg, palette.selection, SEL_NUM, SEL_DEN)
    } else if current.as_ref().is_some_and(inside) {
        mix(bg, palette.search_tint(), SEL_NUM, SEL_DEN)
    } else if other() {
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
    let inside = |&(a, b): &(u16, u16)| col >= a && col < b;
    let current = search.and_then(|s| s.current);
    let other = || search.is_some_and(|s| s.others.iter().any(inside));
    tinted(bg, col, selected, current, other, palette)
}

/// The colours a cell is drawn in: its foreground, and its background after the selection and
/// the search highlights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CellColours {
    pub fg: Rgb,
    pub bg: Rgb,
}

impl CellColours {
    /// The colours of an empty cell: the scheme's own.
    pub(crate) fn plain(palette: &Palette) -> Self {
        Self {
            fg: palette.foreground,
            bg: palette.background,
        }
    }
}

/// The colours drawn under the cursor, from the row already in `grid` (no allocation): the
/// plain colours while the cursor is hidden or outside the grid. On the spacer half of a wide
/// character it is the first half's, whose background spans both.
pub(crate) fn colours_under_cursor(grid: &GridView, palette: &Palette) -> CellColours {
    let c = grid.cursor;
    if !c.visible || c.col >= grid.cols() || c.row >= grid.rows() {
        return CellColours::plain(palette);
    }
    let row = grid.row(c.row);
    let mut col = usize::from(c.col);
    if row.get(col).is_some_and(|cell| cell.wide_spacer) {
        col = col.saturating_sub(1);
    }
    let Some(cell) = row.get(col) else {
        return CellColours::plain(palette);
    };
    let col = col as u16;
    let (fg, bg) = palette.resolve(&cell.style);
    let selected = grid
        .selection
        .and_then(|s| s.cols_on_row(c.row, grid.cols()));
    let current = grid
        .search_current
        .and_then(|s| s.cols_on_row(c.row, grid.cols()));
    let other = || {
        let inside = |m: &SelRange| {
            m.cols_on_row(c.row, grid.cols())
                .is_some_and(|(a, b)| col >= a && col < b)
        };
        grid.search_matches.iter().any(inside)
    };
    CellColours {
        fg,
        bg: tinted(bg, col, selected, current, other, palette),
    }
}

/// The link under the pointer on one row: its column ranges `[c0, c1)` and its look. Empty when no
/// link is on the row.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RowLink<'a> {
    pub cols: &'a [(u16, u16)],
    pub look: LinkLook,
}

impl Default for RowLink<'_> {
    fn default() -> Self {
        Self {
            cols: &[],
            look: LinkLook::Hover,
        }
    }
}

impl RowLink<'_> {
    /// The colour the link draws `col` in, if the link covers it.
    fn color_at(&self, col: u16, palette: &Palette) -> Option<Rgb> {
        self.cols
            .iter()
            .any(|&(a, b)| col >= a && col < b)
            .then_some(match self.look {
                LinkLook::Hover => palette.link_hover,
                LinkLook::Armed => palette.link_armed,
            })
    }
}

/// One row's instances, by layer: `bg` holds one per cell, `fg` [`FG_SLOTS_PER_CELL`] per cell.
/// Reused across rows.
#[derive(Debug, Default)]
pub(crate) struct RowLayers {
    pub bg: Vec<Instance>,
    pub fg: Vec<Instance>,
}

impl RowLayers {
    pub(crate) fn clear(&mut self) {
        self.bg.clear();
        self.fg.clear();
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
    /// The first cell of a joined run: the run's text as one glyph, placed from this cell.
    Run(JoinedRun),
    /// Any other cell of a joined run: no glyph (the run's first cell draws it).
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
            } else if col == first {
                return CellGlyph::Run(*run);
            } else {
                return CellGlyph::Covered;
            }
        }
        CellGlyph::Own
    }
}

/// Appends exactly `cells.len()` background and `cells.len() * FG_SLOTS_PER_CELL` foreground
/// instances for one row. `selected` is the selected column range `[c0, c1)` on this row;
/// `search` the search highlights on it (the selection is drawn over them); `link` the link under
/// the pointer, whose underline takes the underline slot (armed, it tints the text too). With
/// ligatures on, a joined run draws one glyph in its first cell's slot; with them off this is one
/// branch per row and no planner call.
pub(crate) fn build_row(
    ctx: &mut RowCtx<'_>,
    cells: &[DecodedCell],
    row: u16,
    selected: Option<(u16, u16)>,
    search: RowSearch<'_>,
    link: RowLink<'_>,
    out: &mut RowLayers,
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
            link,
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
            link,
            PerCell,
            out,
        );
    }
}

/// The glyph quad for `g` drawn at the cell origin `(x, y)` over `span` cells. A mask glyph may
/// leave its cells (an italic leaning past the right edge): backgrounds are a layer below every
/// glyph, so the overhang shows over the neighbours, but only up to one cell past the span on
/// each side, width and height (ADR-0032). The quad's position, size and UVs are cut together,
/// so the visible part is not stretched. Color glyphs (emoji) scale down to fit the span instead.
fn glyph_instance(
    g: GlyphInfo,
    x: f32,
    y: f32,
    span: u8,
    m: &CellMetrics,
    color: [u8; 4],
) -> Instance {
    let width = m.w * f32::from(span);
    let (w, h) = (g.src.w as f32, g.src.h as f32);
    let uv = [
        g.src.x as f32,
        g.src.y as f32,
        (g.src.x + g.src.w) as f32,
        (g.src.y + g.src.h) as f32,
    ];
    let (pos, size, uv, kind) = if g.color {
        // Centered in the span.
        let s = (width / w).min(m.h / h).min(1.0);
        let size = [w * s, h * s];
        (
            [x + (width - size[0]) / 2.0, y + (m.h - size[1]) / 2.0],
            size,
            uv,
            KIND_COLOR,
        )
    } else {
        clip_overhang(
            [x + g.offset[0], y + g.offset[1]],
            [w, h],
            uv,
            [x - m.w, y - m.h],
            [x + width + m.w, y + 2.0 * m.h],
        )
    };
    Instance {
        pos,
        size,
        uv,
        color,
        kind,
    }
}

/// The part of the mask quad `pos`/`size`/`uv` inside the box `lo..hi`, as `(pos, size, uv, kind)`.
/// The UVs move with the edges (the sheet maps 1 texel to 1 px), so nothing is stretched. A quad
/// wholly outside gets zero width and height.
fn clip_overhang(
    pos: [f32; 2],
    size: [f32; 2],
    uv: [f32; 4],
    lo: [f32; 2],
    hi: [f32; 2],
) -> ([f32; 2], [f32; 2], [f32; 4], u32) {
    let left = (lo[0] - pos[0]).clamp(0.0, size[0]);
    let top = (lo[1] - pos[1]).clamp(0.0, size[1]);
    let right = (pos[0] + size[0] - hi[0]).clamp(0.0, size[0] - left);
    let bottom = (pos[1] + size[1] - hi[1]).clamp(0.0, size[1] - top);
    (
        [pos[0] + left, pos[1] + top],
        [size[0] - left - right, size[1] - top - bottom],
        [uv[0] + left, uv[1] + top, uv[2] - right, uv[3] - bottom],
        KIND_MASK,
    )
}

#[allow(clippy::too_many_arguments)] // `build_row`'s inputs, split for monomorphization
fn build_cells<P: GlyphPlan>(
    atlas: &mut Atlas,
    palette: &Palette,
    cells: &[DecodedCell],
    row: u16,
    selected: Option<(u16, u16)>,
    search: RowSearch<'_>,
    link: RowLink<'_>,
    mut plan: P,
    out: &mut RowLayers,
) {
    let m: CellMetrics = atlas.metrics;
    let y = f32::from(row) * m.h;
    let search = (!search.is_empty()).then_some(&search);
    for (c, cell) in cells.iter().enumerate() {
        let start = out.fg.len();
        out.fg
            .resize(start + FG_SLOTS_PER_CELL, Instance::default());
        if cell.wide_spacer {
            out.bg.push(Instance::default());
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
        out.bg.push(if bg == palette.background {
            Instance::default()
        } else {
            fill(x, y, width, m.h, premul(bg, 1.0))
        });
        let slots = &mut out.fg[start..start + FG_SLOTS_PER_CELL];
        if cell.style.flags & flags::HIDDEN != 0 {
            continue;
        }
        let link_color = link.color_at(col, palette);
        let fg = match (link.look, link_color) {
            (LinkLook::Armed, Some(accent)) => accent,
            _ => fg,
        };
        let fg_px = premul(fg, 1.0);
        let bold = cell.style.flags & flags::BOLD != 0;
        let italic = cell.style.flags & flags::ITALIC != 0;
        match plan.at(c) {
            CellGlyph::Own => {
                let mut chars = cell.text.chars();
                let single = chars.next().filter(|_| chars.next().is_none());
                if let Some(segs) = single.and_then(box_segments) {
                    for (slot, s) in slots[..GLYPH_SLOTS].iter_mut().zip(segs) {
                        if let Some([sx, sy, sw, sh]) = s.to_px([x, y], width, m.h) {
                            *slot = fill(sx, sy, sw, sh, premul(fg, s.alpha));
                        }
                    }
                } else if let Some(g) = atlas.glyph(&cell.text, bold, italic) {
                    slots[0] = glyph_instance(g, x, y, span, &m, fg_px);
                }
            }
            CellGlyph::Run(run) => {
                let mut buf = [0; MAX_LIGATURE_RUN];
                if let Some(g) = cells
                    .get(c..c + usize::from(run.len))
                    .and_then(|run_cells| run_text(run_cells, &mut buf))
                    .and_then(|text| atlas.glyph(text, bold, italic))
                {
                    slots[0] = glyph_instance(g, x, y, run.len, &m, fg_px);
                }
            }
            CellGlyph::Covered => {}
        }
        if let Some(color) = link_color {
            slots[UNDERLINE_SLOT] =
                fill(x, y + m.underline_y, width, m.line_th, premul(color, 1.0));
        } else if cell.style.flags & flags::UNDERLINE != 0 {
            slots[UNDERLINE_SLOT] = fill(x, y + m.underline_y, width, m.line_th, fg_px);
        }
        if cell.style.flags & flags::STRIKE != 0 {
            slots[STRIKE_SLOT] = fill(x, y + m.strike_y, width, m.line_th, fg_px);
        }
    }
}

/// The shape a cursor is drawn in. The wire's [`CursorShape`] also has `Unset` (the program
/// chose none); [`drawn_shape`] resolves it at the render boundary, so "unset" is never stored as
/// the configured shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DrawnShape {
    /// A filled block.
    #[default]
    Block,
    /// A vertical bar at the cell's left edge.
    Beam,
    /// A line along the cell's bottom.
    Underline,
}

/// The shape a configured cursor style draws as.
pub(crate) fn cursor_shape_of(style: CursorStyle) -> DrawnShape {
    match style {
        CursorStyle::Beam => DrawnShape::Beam,
        CursorStyle::Underline => DrawnShape::Underline,
        // `Block`, and any style a newer config adds before the renderer learns it.
        _ => DrawnShape::Block,
    }
}

/// The shape a cursor whose wire shape is `wire` is drawn in: the program's own choice, or
/// `configured` when it chose none (`Unset`, or a shape a newer protocol adds before the renderer
/// learns it).
pub(crate) fn drawn_shape(wire: CursorShape, configured: DrawnShape) -> DrawnShape {
    match wire {
        CursorShape::Block => DrawnShape::Block,
        CursorShape::Beam => DrawnShape::Beam,
        CursorShape::Underline => DrawnShape::Underline,
        _ => configured,
    }
}

/// The cursor quad (zero-size when hidden or outside the grid), in the shape [`drawn_shape`]
/// picks: the program's, or `configured` when it chose none. `under` is what the cell under it
/// is drawn in: the cursor takes another colour where its own, as drawn (the block at
/// [`CURSOR_BLOCK_ALPHA`] over `under.bg`; the thin shapes opaque), would not show against
/// `under.bg` ([`cursor_color_over`]).
pub(crate) fn cursor_instance(
    cursor: CursorView,
    configured: DrawnShape,
    (grid_cols, grid_rows): (u16, u16),
    wide: bool,
    under: CellColours,
    m: &CellMetrics,
    palette: &Palette,
) -> Instance {
    if !cursor.visible || cursor.col >= grid_cols || cursor.row >= grid_rows {
        return Instance::default();
    }
    let (x, y) = (f32::from(cursor.col) * m.w, f32::from(cursor.row) * m.h);
    let w = if wide { m.w * 2.0 } else { m.w };
    let shape = drawn_shape(cursor.shape, configured);
    let alpha = if shape == DrawnShape::Block {
        CURSOR_BLOCK_ALPHA
    } else {
        1.0
    };
    let colour = cursor_color_over(palette.cursor, under.fg, under.bg, alpha);
    match shape {
        DrawnShape::Beam => {
            let t = (m.w / 8.0).round().max(m.line_th);
            fill(x, y, t, m.h, premul(colour, 1.0))
        }
        DrawnShape::Underline => {
            let t = m.line_th.max(1.0);
            fill(x, y + m.h - t, w, t, premul(colour, 1.0))
        }
        DrawnShape::Block => fill(x, y, w, m.h, premul(colour, alpha)),
    }
}

/// The cursor of an unfocused pane: a hollow box over the cell, whatever the shape, so the
/// cursor stays findable without looking like the keyboard's. Its edges take the colour a thin
/// cursor would over `under` ([`cursor_color_over`]). Zero-size when hidden or outside the grid.
pub(crate) fn hollow_cursor(
    cursor: CursorView,
    (grid_cols, grid_rows): (u16, u16),
    wide: bool,
    under: CellColours,
    m: &CellMetrics,
    palette: &Palette,
) -> [Instance; CURSOR_SLOTS] {
    if !cursor.visible || cursor.col >= grid_cols || cursor.row >= grid_rows {
        return [Instance::default(); CURSOR_SLOTS];
    }
    let (x, y) = (f32::from(cursor.col) * m.w, f32::from(cursor.row) * m.h);
    let w = if wide { m.w * 2.0 } else { m.w };
    let t = m.line_th.max(1.0);
    let color = premul(
        cursor_color_over(palette.cursor, under.fg, under.bg, 1.0),
        1.0,
    );
    let side = (m.h - 2.0 * t).max(0.0);
    [
        fill(x, y, w, t, color),
        fill(x, y + m.h - t, w, t, color),
        fill(x, y + t, t, side, color),
        fill(x + w - t, y + t, t, side, color),
    ]
}

/// Test data shared with `benches/build_row.rs`, which pulls the file in with `#[path]`.
#[cfg(test)]
mod mixed_row;

#[cfg(test)]
mod tests {
    use super::mixed_row::{mixed_row, styled};
    use super::*;
    use crate::atlas::{TEST_FAMILY, test_atlas};
    use crate::color::{contrast_ratio, drawn_over};
    use crate::ligature::RunShaper;
    use jetty_config::ColorScheme;
    use jetty_protocol::Color;

    #[test]
    fn writing_a_row_marks_it() {
        let mut g = GridView::new(4, 3);
        g.mark_clean();
        g.row_mut(1)[2].text = "x".into();
        assert_eq!(g.dirty_rows(), [1]);
        g.row_mut(1)[0].text = "y".into();
        g.row_mut(2);
        assert_eq!(g.dirty_rows(), [1, 2], "each row once");
        // A resize between two writes marks every row, not a stale list.
        g.resize(2, 2);
        g.mark_clean();
        g.row_mut(0);
        g.resize(3, 2);
        assert_eq!(
            g.dirty_rows(),
            [0, 1],
            "a resize marks every row of the new size"
        );
        g.mark_clean();
        g.row_mut(1);
        g.row_mut(1);
        assert_eq!(g.dirty_rows(), [1], "marks are reset by mark_clean");
        assert_eq!(g.row(1).len(), 3);
    }

    #[test]
    fn reading_a_row_marks_nothing() {
        let mut g = GridView::new(4, 3);
        g.mark_clean();
        assert_eq!(g.row(1).len(), 4);
        assert_eq!(g.cells().len(), 12);
        assert_eq!(g.dirty_rows(), [] as [u16; 0]);
    }

    #[test]
    fn a_row_past_the_grid_marks_nothing() {
        let mut g = GridView::new(4, 3);
        g.mark_clean();
        assert_eq!(g.row_mut(3), []);
        assert_eq!(g.row_mut(u16::MAX), []);
        assert_eq!(g.row(3), []);
        g.cells_vec_for_test().truncate(5);
        assert!(g.row_mut(2).is_empty(), "an inconsistent grid too");
        assert_eq!(g.dirty_rows(), [] as [u16; 0]);
    }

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

    fn draw(shape: CursorShape, configured: DrawnShape) -> Instance {
        let palette = Palette::new(&jetty_config::ColorScheme::default());
        cursor_instance(
            cursor(shape),
            configured,
            (10, 5),
            false,
            CellColours::plain(&palette),
            &metrics(),
            &palette,
        )
    }

    /// `out` as one cell after another, `[bg, fg slots..]` per cell, so slot indices read as
    /// cell `i / SLOTS_PER_CELL`, slot `i % SLOTS_PER_CELL` (0 the background).
    fn interleaved(out: &RowLayers) -> Vec<Instance> {
        assert_eq!(out.fg.len(), out.bg.len() * FG_SLOTS_PER_CELL);
        out.bg
            .iter()
            .zip(out.fg.chunks(FG_SLOTS_PER_CELL))
            .flat_map(|(bg, fg)| std::iter::once(*bg).chain(fg.iter().copied()))
            .collect()
    }

    /// What a slot draws, in terms that do not depend on the font's pixels.
    #[derive(Clone, Copy, Debug)]
    enum Quad {
        /// The cell's background.
        Background,
        /// The atlas's own glyph for `(text, bold, italic)`.
        Glyph(&'static str, bool, bool),
        Underline,
        Strike,
        /// The one segment of a box-drawing char.
        BoxLine(char),
    }

    const FG: [u8; 4] = [216, 216, 216, 255];
    const SELECTED: [u8; 4] = [42, 45, 48, 255];

    /// `mixed_row` as `build_row` drew it before ligatures existed (captured at 3bd04ec, row 1,
    /// columns 1..3 selected, no search, the `jetty-dark` scheme, named so a change of the
    /// default scheme does not move it): each non-empty slot's index, kind and colour, and what
    /// it draws. It holds no texel rect and no glyph size: [`check_mixed_row`] places fills from
    /// [`CellMetrics`] and checks each glyph quad against the atlas's own [`GlyphInfo`].
    const MIXED_ROW_BEFORE_LIGATURES: &[(usize, u32, [u8; 4], Quad)] = &[
        (
            1,
            KIND_MASK,
            [204, 102, 102, 255],
            Quad::Glyph("a", true, false),
        ),
        (7, KIND_FILL, SELECTED, Quad::Background),
        (8, KIND_MASK, FG, Quad::Glyph("-", false, false)),
        (14, KIND_FILL, SELECTED, Quad::Background),
        (15, KIND_MASK, FG, Quad::Glyph(">", false, false)),
        (22, KIND_MASK, FG, Quad::Glyph("b", false, false)),
        (26, KIND_FILL, FG, Quad::Underline),
        (29, KIND_MASK, FG, Quad::Glyph("=", false, true)),
        (36, KIND_MASK, FG, Quad::Glyph("=", false, false)),
        (41, KIND_FILL, FG, Quad::Strike),
        (43, KIND_FILL, FG, Quad::BoxLine('\u{2500}')),
        (49, KIND_FILL, [0, 0, 200, 255], Quad::Background),
        (64, KIND_MASK, FG, Quad::Glyph("W", false, false)),
        (78, KIND_MASK, FG, Quad::Glyph("!", false, false)),
    ];

    /// Asserts that `out` (row `row`, interleaved) holds exactly the quads of
    /// [`MIXED_ROW_BEFORE_LIGATURES`] for `atlas`'s metrics and glyphs.
    fn check_mixed_row(out: &[Instance], atlas: &mut Atlas, row: u16) {
        let m = atlas.metrics;
        let drawn: Vec<usize> = (0..out.len())
            .filter(|&i| out[i] != Instance::default())
            .collect();
        let want: Vec<usize> = MIXED_ROW_BEFORE_LIGATURES.iter().map(|w| w.0).collect();
        assert_eq!(drawn, want, "the non-empty slots");
        for &(i, kind, color, quad) in MIXED_ROW_BEFORE_LIGATURES {
            let (x, y) = ((i / SLOTS_PER_CELL) as f32 * m.w, f32::from(row) * m.h);
            let got = out[i];
            assert_eq!((got.kind, got.color), (kind, color), "slot {i}: {quad:?}");
            let expected = match quad {
                Quad::Background => fill(x, y, m.w, m.h, color),
                Quad::Underline => fill(x, y + m.underline_y, m.w, m.line_th, color),
                Quad::Strike => fill(x, y + m.strike_y, m.w, m.line_th, color),
                Quad::BoxLine(c) => {
                    let segs = box_segments(c).expect("a box-drawing char");
                    let [sx, sy, sw, sh] = segs[0].to_px([x, y], m.w, m.h).expect("a segment");
                    fill(sx, sy, sw, sh, color)
                }
                Quad::Glyph(text, bold, italic) => {
                    let g = atlas.glyph(text, bold, italic).expect("the font draws it");
                    let src = g.src;
                    Instance {
                        pos: [x + g.offset[0], y + g.offset[1]],
                        size: [src.w as f32, src.h as f32],
                        uv: [
                            src.x as f32,
                            src.y as f32,
                            (src.x + src.w) as f32,
                            (src.y + src.h) as f32,
                        ],
                        color,
                        kind,
                    }
                }
            };
            assert_eq!(got, expected, "slot {i}: {quad:?}");
        }
    }

    /// The scheme `MIXED_ROW_BEFORE_LIGATURES` was captured with.
    fn jetty_dark() -> jetty_config::ColorScheme {
        jetty_config::scheme("jetty-dark").expect("jetty-dark is a built-in scheme")
    }

    #[test]
    fn ligatures_off_builds_identical_instances() {
        let mut atlas = test_atlas(TEST_FAMILY);
        let palette = Palette::new(&jetty_dark());
        let cells = mixed_row();
        let mut layers = RowLayers::default();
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
            RowLink::default(),
            &mut layers,
        );
        let out = interleaved(&layers);
        assert_eq!(out.len(), cells.len() * SLOTS_PER_CELL);
        check_mixed_row(&out, &mut atlas, 1);
    }

    #[test]
    fn font_without_ligatures_draws_as_before() {
        // The test font joins none of the row's candidates (`->` here), so with ligatures on the
        // row draws exactly as with them off.
        let mut atlas = test_atlas(TEST_FAMILY);
        let palette = Palette::new(&jetty_dark());
        let cells = mixed_row();
        let mut planner = LigaturePlanner::new();
        let mut layers = RowLayers::default();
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
            RowLink::default(),
            &mut layers,
        );
        let out = interleaved(&layers);
        check_mixed_row(&out, &mut atlas, 1);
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
        let mut atlas = test_atlas(TEST_FAMILY);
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
        let mut layers = RowLayers::default();
        let mut ctx = RowCtx {
            atlas: &mut atlas,
            palette: &palette,
            ligatures: Some(&mut planner),
        };
        build_row(
            &mut ctx,
            &cells,
            0,
            Some((1, 2)),
            search,
            RowLink::default(),
            &mut layers,
        );
        let out = interleaved(&layers);
        let m = atlas.metrics;
        assert_eq!(out.len(), cells.len() * SLOTS_PER_CELL);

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

        // One glyph for the run, in its first cell's slot, placed from that cell and spanning
        // both; none in the covered cell. Backgrounds are a layer below every glyph, so the
        // covered cell's tint cannot hide it.
        for bg in [SLOTS_PER_CELL, 2 * SLOTS_PER_CELL] {
            assert_ne!(out[bg], Instance::default(), "the run's cells are tinted");
        }
        assert_eq!(glyphs_in(&out, 1), 1);
        assert_eq!(glyphs_in(&out, 2), 0, "no glyph drawn twice");
        let g = out[SLOTS_PER_CELL + 1];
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
    fn a_glyph_wider_than_its_cell_is_drawn_whole() {
        // An italic glyph whose ink leans past its cell (20 px from x = 4 in a 16 px cell) keeps
        // its whole bitmap: it spills into the next cell instead of being cut at the edge.
        let m = metrics();
        let g = GlyphInfo {
            src: crate::atlas::Rect {
                x: 100,
                y: 50,
                w: 20,
                h: 10,
            },
            offset: [4.0, -3.0],
            color: false,
        };
        let fg = [1, 2, 3, 255];
        let inst = glyph_instance(g, 32.0, 64.0, 1, &m, fg);
        assert_eq!(inst.kind, KIND_MASK);
        assert_eq!(inst.pos, [36.0, 61.0]);
        assert_eq!(inst.size, [20.0, 10.0]);
        assert_eq!(inst.uv, [100.0, 50.0, 120.0, 60.0]);
        assert_eq!(inst.color, fg);
    }

    /// A mask glyph of `w` x `h` texels at sheet (100, 50), drawn `(ox, oy)` from its cell.
    fn mask(w: u32, h: u32, ox: f32, oy: f32) -> GlyphInfo {
        GlyphInfo {
            src: crate::atlas::Rect {
                x: 100,
                y: 50,
                w,
                h,
            },
            offset: [ox, oy],
            color: false,
        }
    }

    #[test]
    fn an_overhang_past_one_cell_is_clipped() {
        // Cells are 16 x 32; one cell at (32, 64) allows x 16..64 and y 32..128.
        let m = metrics();
        let fg = [1, 2, 3, 255];
        let at = |g, span| glyph_instance(g, 32.0, 64.0, span, &m, fg);

        // Ink 8 px past the allowed right edge (bitmap 40 wide ends at 72): clipped at 64, and
        // the UVs shrink with it, so the visible part is not stretched.
        let a = at(mask(40, 10, 0.0, 0.0), 1);
        assert_eq!((a.pos, a.size), ([32.0, 64.0], [32.0, 10.0]));
        assert_eq!(a.uv, [100.0, 50.0, 132.0, 60.0]);

        // Ink exactly one cell past the cell's edge (ends at 64) is kept whole.
        let b = at(mask(32, 10, 0.0, 0.0), 1);
        assert_eq!((b.pos, b.size), ([32.0, 64.0], [32.0, 10.0]));
        assert_eq!(b.uv, [100.0, 50.0, 132.0, 60.0]);

        // Left and above (negative offsets): spans x 2..42 and y 14..74, cut at x 16 and y 32.
        let c = at(mask(40, 60, -30.0, -50.0), 1);
        assert_eq!((c.pos, c.size), ([16.0, 32.0], [26.0, 42.0]));
        assert_eq!(c.uv, [114.0, 68.0, 140.0, 110.0]);

        // A wide cell's span is two cells: the box reaches x 80, so a 64-wide bitmap is cut at 80.
        let d = at(mask(64, 10, 0.0, 0.0), 2);
        assert_eq!((d.pos, d.size), ([32.0, 64.0], [48.0, 10.0]));
        assert_eq!(d.uv, [100.0, 50.0, 148.0, 60.0]);

        // A 16-cell ligature run: ink inside its span (x 32..288, box to 304) is kept whole.
        let e = at(mask(200, 10, 0.0, 0.0), 16);
        assert_eq!(e.size, [200.0, 10.0]);
        assert_eq!(e.uv, [100.0, 50.0, 300.0, 60.0]);

        // A bitmap 16 cells tall (512 px from y = 64) is cut at y 128.
        let f = at(mask(10, 512, 0.0, 0.0), 1);
        assert_eq!((f.pos, f.size), ([32.0, 64.0], [10.0, 64.0]));
        assert_eq!(f.uv, [100.0, 50.0, 110.0, 114.0]);

        // Ink wholly outside the box leaves nothing to draw.
        let g = at(mask(10, 10, 100.0, 0.0), 1);
        assert_eq!(g.size[0], 0.0);

        // Color glyphs still scale to fit: 40 x 10 into one 16 x 32 cell is scale 0.4.
        let color = GlyphInfo {
            color: true,
            ..mask(40, 10, 0.0, 0.0)
        };
        let h = at(color, 1);
        assert_eq!((h.pos, h.size), ([32.0, 78.0], [16.0, 4.0]));
        assert_eq!(h.uv, [100.0, 50.0, 140.0, 60.0]);
    }

    #[test]
    fn unset_cursor_uses_the_configured_style() {
        let beam = draw(CursorShape::Beam, DrawnShape::Block);
        assert_eq!(beam.size, [2.0, 32.0], "a 2 px bar the cell's height");
        assert_eq!(draw(CursorShape::Unset, DrawnShape::Beam), beam);
        let underline = draw(CursorShape::Underline, DrawnShape::Block);
        assert_eq!(underline.size, [16.0, 2.0]);
        assert_eq!(draw(CursorShape::Unset, DrawnShape::Underline), underline);
        let block = draw(CursorShape::Block, DrawnShape::Block);
        assert_eq!(block.size, [16.0, 32.0]);
        assert_eq!(draw(CursorShape::Unset, DrawnShape::Block), block);
        // The program's own choice wins over the setting.
        assert_eq!(draw(CursorShape::Block, DrawnShape::Beam), block);
        assert_eq!(draw(CursorShape::Beam, DrawnShape::Underline), beam);
        assert_eq!(beam.pos, [32.0, 32.0]);
    }

    #[test]
    fn every_cursor_style_maps_to_a_shape() {
        // The configured styles: each is a shape, so none is "unset".
        assert_eq!(cursor_shape_of(CursorStyle::Block), DrawnShape::Block);
        assert_eq!(cursor_shape_of(CursorStyle::Beam), DrawnShape::Beam);
        assert_eq!(
            cursor_shape_of(CursorStyle::Underline),
            DrawnShape::Underline
        );
        // The wire's shapes: the program's own choice wins; unset draws the configured shape.
        for configured in SHAPES {
            assert_eq!(
                drawn_shape(CursorShape::Block, configured),
                DrawnShape::Block
            );
            assert_eq!(drawn_shape(CursorShape::Beam, configured), DrawnShape::Beam);
            assert_eq!(
                drawn_shape(CursorShape::Underline, configured),
                DrawnShape::Underline
            );
            assert_eq!(drawn_shape(CursorShape::Unset, configured), configured);
        }
    }

    #[test]
    fn an_unfocused_cursor_is_a_hollow_box_whatever_the_shape() {
        let palette = Palette::new(&jetty_config::ColorScheme::default());
        let under = CellColours::plain(&palette);
        let color = premul(
            cursor_color_over(palette.cursor, under.fg, under.bg, 1.0),
            1.0,
        );
        let hollow = |c: CursorView, wide: bool| {
            hollow_cursor(c, (10, 5), wide, under, &metrics(), &palette)
        };
        for shape in [CursorShape::Block, CursorShape::Beam, CursorShape::Unset] {
            // Cell (row 1, col 2) of 16 × 32 px, edges 2 px (the line thickness).
            let rects: Vec<_> = hollow(cursor(shape), false)
                .iter()
                .map(|i| (i.pos, i.size, i.color))
                .collect();
            assert_eq!(
                rects,
                [
                    ([32.0, 32.0], [16.0, 2.0], color),
                    ([32.0, 62.0], [16.0, 2.0], color),
                    ([32.0, 34.0], [2.0, 28.0], color),
                    ([46.0, 34.0], [2.0, 28.0], color),
                ],
                "{shape:?}"
            );
        }
        // A wide character's box covers both cells.
        let wide = hollow(cursor(CursorShape::Block), true);
        assert_eq!((wide[0].size, wide[3].pos), ([32.0, 2.0], [62.0, 34.0]));
        // Hidden: nothing.
        let mut hidden = cursor(CursorShape::Block);
        hidden.visible = false;
        assert!(
            hollow(hidden, false)
                .iter()
                .all(|i| *i == Instance::default())
        );
    }

    #[test]
    fn hidden_cursor_draws_nothing_whatever_the_style() {
        let palette = Palette::new(&jetty_config::ColorScheme::default());
        let mut c = cursor(CursorShape::Unset);
        c.visible = false;
        let under = CellColours::plain(&palette);
        let inst = cursor_instance(
            c,
            DrawnShape::Beam,
            (10, 5),
            false,
            under,
            &metrics(),
            &palette,
        );
        assert_eq!(inst, Instance::default());
    }

    /// A 10 by 5 grid whose cursor (col 2, row 1) is on `cell`, and the quad it draws.
    fn quad_over(cell: DecodedCell, shape: DrawnShape, scheme: &ColorScheme) -> Instance {
        let mut g = GridView::new(10, 5);
        g.cells[10 + 2] = cell;
        g.cursor = cursor(CursorShape::Unset);
        quad_in(&g, shape, scheme)
    }

    fn quad_in(g: &GridView, shape: DrawnShape, scheme: &ColorScheme) -> Instance {
        let palette = Palette::new(scheme);
        let wide = g
            .row(g.cursor.row)
            .get(2)
            .is_some_and(|c| c.style.flags & flags::WIDE != 0);
        cursor_instance(
            g.cursor,
            shape,
            (g.cols, g.rows),
            wide,
            colours_under_cursor(g, &palette),
            &metrics(),
            &palette,
        )
    }

    const SHAPES: [DrawnShape; 3] = [DrawnShape::Block, DrawnShape::Beam, DrawnShape::Underline];

    /// Two colours within rounding of a premultiplied 0.6 alpha (two per channel).
    macro_rules! assert_near {
        ($a:expr, $b:expr) => {
            assert!(near($a, $b))
        };
        ($a:expr, $b:expr, $($arg:tt)+) => {
            assert!(near($a, $b), $($arg)+)
        };
    }

    fn near(a: Rgb, b: Rgb) -> bool {
        let d = |x: u8, y: u8| x.abs_diff(y) <= 2;
        d(a.0, b.0) && d(a.1, b.1) && d(a.2, b.2)
    }

    /// The quad's colour with its premultiplied alpha divided out.
    fn rgb_of(q: &Instance) -> Rgb {
        let a = f32::from(q.color[3]) / 255.0;
        let un = |v: u8| (f32::from(v) / a).round() as u8;
        Rgb(un(q.color[0]), un(q.color[1]), un(q.color[2]))
    }

    #[test]
    fn the_cursor_contrasts_with_an_inverse_blank_cell() {
        let scheme = ColorScheme::default();
        assert_eq!(scheme.cursor, scheme.foreground, "the default scheme");
        let blank = styled(" ", Color::Default, Color::Default, flags::INVERSE);
        for shape in SHAPES {
            let q = quad_over(blank.clone(), shape, &scheme);
            assert_ne!(q.size, [0.0, 0.0], "{shape:?} is drawn");
            let drawn = rgb_of(&q);
            // The cell is drawn on the scheme's foreground; the cursor takes its foreground.
            assert_near!(drawn, scheme.background, "{shape:?}");
            assert!(contrast_ratio(drawn, scheme.foreground) >= 1.5, "{shape:?}");
        }
    }

    #[test]
    fn the_cursor_keeps_its_colour_where_it_already_contrasts() {
        let scheme = ColorScheme::default();
        let plain = styled("a", Color::Default, Color::Default, 0);
        let on_red = styled("a", Color::Default, Color::Rgb(200, 0, 0), 0);
        for shape in SHAPES {
            assert_near!(
                rgb_of(&quad_over(plain.clone(), shape, &scheme)),
                scheme.cursor
            );
            assert_near!(
                rgb_of(&quad_over(on_red.clone(), shape, &scheme)),
                scheme.cursor
            );
        }
    }

    #[test]
    fn a_cell_whose_foreground_equals_its_background_gets_black_or_white() {
        let scheme = ColorScheme::default();
        let same = Color::Rgb(250, 250, 250);
        let cell = styled("x", same, same, 0);
        let drawn = rgb_of(&quad_over(cell, DrawnShape::Block, &scheme));
        assert_near!(
            drawn,
            Rgb(0, 0, 0),
            "cursor, foreground and background all fail"
        );
        let dark = Color::Rgb(5, 5, 5);
        let cell = styled("x", dark, dark, 0);
        assert_near!(
            rgb_of(&quad_over(cell, DrawnShape::Beam, &scheme)),
            scheme.cursor
        );
        // Cursor white on white with the foreground the same white: black.
        let white = Color::Rgb(255, 255, 255);
        let cell = styled("x", white, white, 0);
        assert_near!(
            rgb_of(&quad_over(cell, DrawnShape::Underline, &scheme)),
            Rgb(0, 0, 0)
        );
    }

    #[test]
    fn a_scheme_whose_cursor_equals_its_background_still_shows_it() {
        let mut scheme = ColorScheme::default();
        scheme.cursor = scheme.background;
        let blank = styled(" ", Color::Default, Color::Default, 0);
        for shape in SHAPES {
            let drawn = rgb_of(&quad_over(blank.clone(), shape, &scheme));
            assert_near!(drawn, scheme.foreground, "{shape:?}");
        }
    }

    /// A grey that, drawn as the block (at `CURSOR_BLOCK_ALPHA`), contrasts with `bg` by 1.5 but
    /// not with `tinted`: the cursor colour that a tint, and only a tint, takes away.
    fn grey_the_tint_hides(bg: Rgb, tinted: Rgb) -> Rgb {
        let shown = |g, over| contrast_ratio(drawn_over(g, over, CURSOR_BLOCK_ALPHA), over);
        (0..=255u8)
            .map(|v| Rgb(v, v, v))
            .find(|&g| shown(g, bg) >= 1.5 && shown(g, tinted) < 1.5)
            .expect("a grey the tint hides")
    }

    #[test]
    fn the_thin_cursors_keep_a_dim_colour_the_block_replaces() {
        // Grey 44 on black contrasts by 1.5 opaque, but drawn at the block's 0.6 it shows as
        // grey 26 and does not.
        let mut scheme = ColorScheme::default();
        scheme.background = Rgb(0, 0, 0);
        scheme.foreground = Rgb(255, 255, 255);
        scheme.cursor = Rgb(44, 44, 44);
        let plain = styled("a", Color::Default, Color::Default, 0);
        assert_near!(
            rgb_of(&quad_over(plain.clone(), DrawnShape::Block, &scheme)),
            scheme.foreground
        );
        for shape in [DrawnShape::Beam, DrawnShape::Underline] {
            assert_near!(
                rgb_of(&quad_over(plain.clone(), shape, &scheme)),
                scheme.cursor,
                "{shape:?}"
            );
        }
    }

    #[test]
    fn the_cursor_follows_the_selection_and_search_tints() {
        let palette = Palette::new(&ColorScheme::default());
        let bg = palette.background;
        let mut g = GridView::new(10, 5);
        g.cursor = cursor(CursorShape::Block);
        let sr = |c0, c1| SelRange {
            start: (1, c0),
            end: (1, c1),
            block: false,
        };
        let tint = |t, n, d| mix(bg, t, n, d);
        let cases = [
            (tint(palette.selection, SEL_NUM, SEL_DEN), "selection"),
            (tint(palette.search_tint(), SEL_NUM, SEL_DEN), "current"),
            (tint(palette.search_tint(), MATCH_NUM, MATCH_DEN), "match"),
        ];
        for (tinted, what) in cases {
            let mut s = ColorScheme::default();
            s.cursor = grey_the_tint_hides(bg, tinted);
            g.selection = None;
            g.search_current = None;
            g.search_matches.clear();
            let quad = |g: &GridView| rgb_of(&quad_in(g, DrawnShape::Block, &s));
            assert_near!(quad(&g), s.cursor, "{what}: no tint");
            match what {
                "selection" => g.selection = Some(sr(0, 9)),
                "current" => g.search_current = Some(sr(2, 2)),
                _ => g.search_matches = vec![sr(0, 4)],
            }
            assert_near!(quad(&g), palette.foreground, "{what}: tinted");
        }
    }

    #[test]
    fn the_colours_under_the_cursor_are_the_ones_build_row_draws() {
        let scheme = ColorScheme::default();
        let palette = Palette::new(&scheme);
        let mut g = GridView::new(10, 5);
        g.cursor = cursor(CursorShape::Block);
        g.cells[12] = styled("a", Color::Indexed(1), Color::Indexed(4), flags::DIM);
        g.selection = Some(SelRange {
            start: (1, 1),
            end: (1, 3),
            block: false,
        });
        let (fg, bg) = palette.resolve(&g.cells[12].style);
        let want = CellColours {
            fg,
            bg: mix(bg, palette.selection, SEL_NUM, SEL_DEN),
        };
        assert_eq!(colours_under_cursor(&g, &palette), want);
        let mut atlas = test_atlas(TEST_FAMILY);
        let mut ctx = RowCtx {
            atlas: &mut atlas,
            palette: &palette,
            ligatures: None,
        };
        let mut out = RowLayers::default();
        let sel = g.selection.and_then(|s| s.cols_on_row(1, 10));
        build_row(
            &mut ctx,
            g.row(1),
            1,
            sel,
            RowSearch::default(),
            RowLink::default(),
            &mut out,
        );
        assert_eq!(
            out.bg[2].color,
            premul(want.bg, 1.0),
            "the drawn background"
        );
        assert_eq!(
            out.fg[2 * FG_SLOTS_PER_CELL].color,
            premul(want.fg, 1.0),
            "the drawn glyph"
        );
    }

    #[test]
    fn on_the_spacer_half_of_a_wide_character_the_cursor_reads_the_first_half() {
        let scheme = ColorScheme::default();
        let mut g = GridView::new(10, 5);
        let mut wide = styled(
            "\u{4e2d}",
            Color::Default,
            Color::Default,
            flags::INVERSE | flags::WIDE,
        );
        wide.wide_spacer = false;
        let mut spacer = styled("", Color::Default, Color::Default, 0);
        spacer.wide_spacer = true;
        g.cells[11] = wide;
        g.cells[12] = spacer;
        g.cursor = cursor(CursorShape::Block);
        let q = quad_in(&g, DrawnShape::Block, &scheme);
        assert_near!(
            rgb_of(&q),
            scheme.background,
            "the first half's inverse colours"
        );
    }

    #[test]
    fn a_hidden_cursor_or_one_outside_the_grid_draws_nothing_and_reads_plain_colours() {
        let scheme = ColorScheme::default();
        let palette = Palette::new(&scheme);
        let mut g = GridView::new(10, 5);
        g.cells[12] = styled(" ", Color::Default, Color::Default, flags::INVERSE);
        g.cursor = cursor(CursorShape::Block);
        g.cursor.visible = false;
        assert_eq!(quad_in(&g, DrawnShape::Block, &scheme), Instance::default());
        assert_eq!(
            colours_under_cursor(&g, &palette),
            CellColours::plain(&palette)
        );
        g.cursor.visible = true;
        g.cursor.col = 10;
        assert_eq!(quad_in(&g, DrawnShape::Block, &scheme), Instance::default());
        assert_eq!(
            colours_under_cursor(&g, &palette),
            CellColours::plain(&palette)
        );
        g.cursor.col = 2;
        g.cursor.row = 5;
        assert_eq!(
            colours_under_cursor(&g, &palette),
            CellColours::plain(&palette)
        );
        // An inconsistent grid has no cell to read.
        g.cursor.row = 1;
        g.cells.clear();
        assert_eq!(
            colours_under_cursor(&g, &palette),
            CellColours::plain(&palette)
        );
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
        let current = cell_bg(bg, 3, None, Some(&search), &palette);
        let other = cell_bg(bg, 7, None, Some(&search), &palette);
        assert_eq!(current, mix(bg, tint, 3, 5));
        assert_eq!(other, mix(bg, tint, 1, 3));
        assert_ne!(current, other);
        assert_eq!(
            cell_bg(bg, 5, None, Some(&search), &palette),
            bg,
            "between matches"
        );
        // The current match wins where it overlaps another.
        let overlap = RowSearch {
            current: Some((0, 1)),
            others: &others,
        };
        assert_eq!(cell_bg(bg, 0, None, Some(&overlap), &palette), current);
        // The selection is drawn over both, as before.
        let selected = cell_bg(bg, 3, Some((3, 4)), Some(&search), &palette);
        assert_eq!(selected, mix(bg, palette.selection, SEL_NUM, SEL_DEN));
        assert_eq!(cell_bg(bg, 3, None, Some(&search), &palette), current);
        assert_eq!(cell_bg(bg, 3, None, None, &palette), bg);
        assert!(RowSearch::default().is_empty());
    }

    #[test]
    fn link_underline_covers_its_columns() {
        let mut atlas = test_atlas(TEST_FAMILY);
        let mut palette = Palette::new(&jetty_config::ColorScheme::default());
        palette.link_hover = Rgb(1, 2, 3);
        palette.link_armed = Rgb(200, 100, 50);
        let d = Color::Default;
        let cells: Vec<DecodedCell> = "abcdef"
            .chars()
            .map(|c| styled(&c.to_string(), d, d, 0))
            .collect();
        let m = atlas.metrics;
        let underline =
            |out: &[Instance], cell: usize| out[cell * SLOTS_PER_CELL + 1 + UNDERLINE_SLOT];
        let glyph = |out: &[Instance], cell: usize| out[cell * SLOTS_PER_CELL + 1];
        for (look, color) in [
            (LinkLook::Hover, palette.link_hover),
            (LinkLook::Armed, palette.link_armed),
        ] {
            let mut layers = RowLayers::default();
            let mut ctx = RowCtx {
                atlas: &mut atlas,
                palette: &palette,
                ligatures: None,
            };
            let cols = [(1, 3), (5, 6)];
            let link = RowLink { cols: &cols, look };
            build_row(
                &mut ctx,
                &cells,
                2,
                None,
                RowSearch::default(),
                link,
                &mut layers,
            );
            let out = interleaved(&layers);
            for c in [1, 2, 5] {
                let u = underline(&out, c);
                assert_eq!(u.kind, KIND_FILL, "{look:?} cell {c}");
                assert_eq!(
                    u.pos,
                    [c as f32 * m.w, 2.0 * m.h + m.underline_y],
                    "{look:?} cell {c}"
                );
                assert_eq!(u.size, [m.w, m.line_th], "{look:?} cell {c}");
                assert_eq!(u.color, premul(color, 1.0), "{look:?} cell {c}");
            }
            for c in [0, 3, 4] {
                assert_eq!(underline(&out, c), Instance::default(), "{look:?} cell {c}");
                assert_eq!(
                    glyph(&out, c).color,
                    premul(palette.foreground, 1.0),
                    "{look:?} cell {c}"
                );
            }
            // Armed tints the text too; plain hover leaves it.
            let text = if look == LinkLook::Armed {
                color
            } else {
                palette.foreground
            };
            assert_eq!(glyph(&out, 1).color, premul(text, 1.0), "{look:?}");
        }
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
    fn every_box_character_fits_its_glyph_slots() {
        let mut known = 0;
        for cp in 0..=char::MAX as u32 {
            let Some(ch) = char::from_u32(cp) else {
                continue;
            };
            if let Some(segs) = box_segments(ch) {
                known += 1;
                assert!(
                    segs.len() <= GLYPH_SLOTS,
                    "U+{cp:04X} has {} segments, over the {GLYPH_SLOTS} glyph slots",
                    segs.len()
                );
            }
        }
        assert!(known > 100, "box_segments knew only {known} characters");
    }
}
