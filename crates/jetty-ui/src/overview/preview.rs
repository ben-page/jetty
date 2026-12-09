//! The live preview: which rows of the previewed terminal fit, the copy of
//! them the window draws, and drawing it.
//!
//! The previewed terminal keeps the size its own window gave it until the
//! keyboard moves into the preview; then the window resizes it to the
//! preview's fit until the keyboard leaves (see `app::preview_hold`). Until
//! then its grid is usually larger than the preview. [`PreviewGrid`] holds
//! the part that fits, at the window's font size: the columns from the left
//! and the rows [`visible_rows`] picks.
//! It is copied only when the terminal's screen, the terminal or the fit
//! changed, and only changed rows are marked for the renderer.

use std::ops::Range;

use egui::{Color32, Rect, Ui};
use jetty_protocol::TerminalId;
use jetty_render::grid::GridView;
use jetty_render::pipeline::TermCallback;

/// The renderer key the preview draws under. The server hands out terminal
/// ids in sequence from 1, so no terminal has this one; a key of its own
/// keeps the preview's GPU state apart from a pane's when the window
/// previews one of its own terminals at another size.
pub(crate) fn preview_key() -> TerminalId {
    TerminalId::from(u64::MAX)
}

/// The rows drawn when a grid of `rows` rows is shown in `fit` rows: all of
/// them when they fit; else the bottom `fit` rows when the cursor is among
/// them, or the `fit` rows ending at the cursor row when it is higher up (a
/// shell with a short history shows its prompt and what is above it). A
/// cursor past the grid counts as on its last row.
#[must_use]
pub fn visible_rows(rows: u16, fit: u16, cursor_row: u16) -> Range<u16> {
    if rows <= fit {
        return 0..rows;
    }
    if fit == 0 {
        return 0..0;
    }
    let bottom = rows - fit;
    let cursor = cursor_row.min(rows - 1);
    let start = if cursor >= bottom {
        bottom
    } else {
        (cursor + 1).saturating_sub(fit)
    };
    start..start + fit
}

/// What a copy was made from: the terminal, the fit and the source's size
/// (`(cols, rows)` each).
type Copied = (TerminalId, (u16, u16), (u16, u16));

/// The part of the previewed terminal's grid that fits the preview.
#[derive(Debug, Default)]
pub(crate) struct PreviewGrid {
    /// What the renderer draws (under [`preview_key`]).
    pub(crate) grid: GridView,
    /// The terminal and fit last copied, with the source's size.
    copied: Option<Copied>,
    /// The source changed since the last copy.
    stale: bool,
}

impl PreviewGrid {
    /// The previewed terminal's screen changed: copy it again at the next
    /// [`sync`](Self::sync).
    pub(crate) fn mark_stale(&mut self) {
        self.stale = true;
    }

    /// Copies the part of `src` (terminal `term`'s grid) that fits `fit`
    /// `(cols, rows)`, unless nothing changed since the last copy. Rows whose
    /// cells differ are marked dirty; a new size marks every row.
    pub(crate) fn sync(&mut self, term: TerminalId, src: &GridView, fit: (u16, u16)) {
        let key = (term, fit, (src.cols, src.rows));
        if !self.stale && self.copied == Some(key) {
            return;
        }
        self.stale = false;
        self.copied = Some(key);
        let cols = if src.is_consistent() {
            src.cols.min(fit.0)
        } else {
            0
        };
        let range = visible_rows(src.rows, fit.1, src.cursor.row);
        let rows = if cols == 0 {
            0
        } else {
            range.end - range.start
        };
        let g = &mut self.grid;
        if (g.cols, g.rows) != (cols, rows) || !g.is_consistent() {
            g.resize(cols, rows);
        }
        let width = usize::from(cols);
        for (to, from) in (0..rows).zip(range.clone()) {
            let start = usize::from(to) * width;
            let Some(dst) = g.cells.get_mut(start..start + width) else {
                continue;
            };
            let mut changed = false;
            for (d, s) in dst.iter_mut().zip(src.row(from)) {
                if d != s {
                    d.text.clone_from(&s.text);
                    d.style = s.style;
                    d.wide_spacer = s.wide_spacer;
                    changed = true;
                }
            }
            if changed {
                g.dirty_rows.push(to);
            }
        }
        let mut cursor = src.cursor;
        cursor.visible = cursor.visible && range.contains(&cursor.row) && cursor.col < cols;
        cursor.row = cursor.row.saturating_sub(range.start);
        g.cursor = cursor;
        g.selection = None;
    }
}

/// Space between the preview's grid and the edge of its fill, in points.
pub(crate) const PREVIEW_PAD: f32 = 10.0;

/// Draws the preview pane: the terminal's title on top, then its grid
/// (prepared under [`preview_key`] into `grid`, the snapped grid rect) on a
/// rounded fill or, with nothing previewed, a hint. `focused` draws the
/// keyboard's outline; unfocused the fill alone sets it apart.
pub(super) fn draw(
    ui: &Ui,
    title_rect: Rect,
    grid: Option<Rect>,
    title: &str,
    focused: bool,
    bg: Color32,
) {
    let painter = ui.painter();
    let visuals = ui.visuals();
    let font = egui::TextStyle::Body.resolve(ui.style());
    painter.text(
        title_rect.left_center(),
        egui::Align2::LEFT_CENTER,
        title,
        font,
        visuals.strong_text_color(),
    );
    let Some(rect) = grid else {
        return;
    };
    let pane = rect.expand(PREVIEW_PAD);
    let radius = egui::CornerRadius::same(8);
    painter.rect_filled(pane, radius, bg);
    painter.add(egui_wgpu::Callback::new_paint_callback(
        rect,
        TermCallback {
            term: preview_key(),
        },
    ));
    if focused {
        painter.rect_stroke(
            pane,
            radius,
            egui::Stroke::new(1.0, visuals.selection.bg_fill),
            egui::StrokeKind::Inside,
        );
    }
}
