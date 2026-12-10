//! The CPU half of a window's renderer: the atlas and the drawing settings every terminal shares,
//! built without a GPU device.

use crate::atlas::{Atlas, CellMetrics, FontFamilies};
use crate::color::Palette;
use crate::grid::{DrawnShape, RowCtx, RowLayers, RowLink, RowSearch, build_row, cursor_shape_of};
use crate::ligature::LigaturePlanner;
use cosmic_text::fontdb;
use jetty_config::{ColorScheme, CursorStyle, FontSettings, Rgb};
use jetty_protocol::DecodedCell;

/// The atlas, palette, cursor shape, opacity and ligature planner of one window, and the epoch
/// that tells renderers when instances they built from these went stale.
pub(crate) struct CpuState {
    atlas: Atlas,
    palette: Palette,
    /// The configured shape, drawn for a cursor the program left unset.
    cursor_shape: DrawnShape,
    /// How opaque the default background is, 0.0 to 1.0.
    opacity: f32,
    /// How far an unfocused pane is dimmed toward the default background, 0.0 to 1.0. A
    /// uniform, so changing it bumps no epoch and rebuilds no row.
    unfocused_dim: f32,
    /// The ligature planner while `[font] ligatures` is on.
    ligatures: Option<LigaturePlanner>,
    /// The link colours the window chose (`(hover, armed)`), kept over a new colour scheme.
    link_colors: Option<(Rgb, Rgb)>,
    /// Bumped when a setting kept here changes: colours, cursor shape, opacity or ligatures. The
    /// font's changes bump the atlas's own epoch instead.
    settings_epoch: u64,
}

impl CpuState {
    /// The state for `atlas`, drawing in `colors`, with ligatures on when `ligatures` says so.
    pub(crate) fn new(atlas: Atlas, ligatures: bool, colors: &ColorScheme) -> Self {
        Self {
            atlas,
            palette: Palette::new(colors),
            cursor_shape: DrawnShape::Block,
            opacity: 1.0,
            unfocused_dim: 0.0,
            ligatures: ligatures.then(LigaturePlanner::new),
            link_colors: None,
            settings_epoch: 0,
        }
    }

    /// Changes when anything cached in instances became invalid: the atlas's epoch (eviction,
    /// font change) plus the settings epoch.
    pub(crate) fn epoch(&self) -> u64 {
        self.atlas.epoch() + self.settings_epoch
    }

    /// Applies a new color scheme; all grids rebuild on their next `prepare` when it changed.
    pub(crate) fn set_colors(&mut self, c: &ColorScheme) {
        let mut palette = Palette::new(c);
        if let Some((hover, armed)) = self.link_colors {
            palette.link_hover = hover;
            palette.link_armed = armed;
        }
        if palette != self.palette {
            self.palette = palette;
            self.settings_epoch += 1;
        }
    }

    /// Applies the link colours: `hover` underlines the link under the pointer, `armed` draws an
    /// armed link's text and underline. They outlast [`set_colors`](Self::set_colors); all grids
    /// rebuild on their next `prepare` when they changed.
    pub(crate) fn set_link_colors(&mut self, hover: Rgb, armed: Rgb) {
        if self.link_colors != Some((hover, armed)) {
            self.link_colors = Some((hover, armed));
            self.palette.link_hover = hover;
            self.palette.link_armed = armed;
            self.settings_epoch += 1;
        }
    }

    /// Applies the configured cursor style (the shape drawn when the program chose none); all
    /// grids rebuild on their next `prepare` when it changed.
    pub(crate) fn set_cursor_style(&mut self, style: CursorStyle) {
        let shape = cursor_shape_of(style);
        if shape != self.cursor_shape {
            self.cursor_shape = shape;
            self.settings_epoch += 1;
        }
    }

    /// Applies the background opacity (clamped to 0.0..=1.0; NaN reads as 1.0); all grids
    /// rebuild on their next `prepare` when it changed.
    pub(crate) fn set_opacity(&mut self, opacity: f32) {
        let opacity = if opacity.is_nan() {
            1.0
        } else {
            opacity.clamp(0.0, 1.0)
        };
        if opacity.to_bits() != self.opacity.to_bits() {
            self.opacity = opacity;
            self.settings_epoch += 1;
        }
    }

    /// Sets how far an unfocused grid is dimmed (clamped to 0.0..=1.0; NaN reads as 0.0).
    pub(crate) fn set_unfocused_dim(&mut self, dim: f32) {
        self.unfocused_dim = if dim.is_nan() {
            0.0
        } else {
            dim.clamp(0.0, 1.0)
        };
    }

    /// Applies a new font/scale and fallback list; the atlas bumps its own epoch.
    pub(crate) fn set_font(&mut self, f: &FontSettings, scale: f32) {
        self.atlas.set_font(f, scale);
        if let Some(planner) = &mut self.ligatures {
            planner.clear();
        }
    }

    /// Turns programming ligatures on or off; all grids rebuild on their next `prepare` when it
    /// changed. Off drops the planner and its cache.
    pub(crate) fn set_ligatures(&mut self, on: bool) {
        if on != self.ligatures.is_some() {
            self.ligatures = on.then(LigaturePlanner::new);
            self.settings_epoch += 1;
        }
    }

    /// Applies a new emoji font; the atlas bumps its own epoch when the name changed.
    pub(crate) fn set_emoji_font(&mut self, emoji: &str) {
        self.atlas.set_emoji_font(emoji);
    }

    /// The installed font families (see [`Atlas::font_families`]).
    pub(crate) fn font_families(&self) -> FontFamilies {
        self.atlas.font_families()
    }

    /// The cell metrics of the current font and scale.
    pub(crate) fn metrics(&self) -> &CellMetrics {
        &self.atlas.metrics
    }

    pub(crate) fn palette(&self) -> &Palette {
        &self.palette
    }

    pub(crate) fn cursor_shape(&self) -> DrawnShape {
        self.cursor_shape
    }

    pub(crate) fn opacity(&self) -> f32 {
        self.opacity
    }

    pub(crate) fn unfocused_dim(&self) -> f32 {
        self.unfocused_dim
    }

    pub(crate) fn atlas_mut(&mut self) -> &mut Atlas {
        &mut self.atlas
    }

    /// What building a row reads and caches into.
    pub(crate) fn row_ctx(&mut self) -> RowCtx<'_> {
        RowCtx {
            atlas: &mut self.atlas,
            palette: &self.palette,
            ligatures: self.ligatures.as_mut(),
        }
    }
}

/// A hook for the CPU bench (`benches/build_row.rs`): builds one row as `prepare` does, with no
/// GPU device. Not part of the API.
#[doc(hidden)]
pub struct RowBench {
    cpu: CpuState,
    out: RowLayers,
}

impl RowBench {
    /// Draws with the faces in `db` alone ([`Atlas::with_font_db`]) for `font` at scale 1, in
    /// the default colours, with ligatures on when `font.ligatures` says so.
    #[must_use]
    pub fn with_font_db(db: fontdb::Database, font: &FontSettings) -> Self {
        // The emoji family only matters for emoji, which `db` need not hold.
        let atlas = Atlas::with_font_db(db, font, "Noto Color Emoji", 1.0);
        Self {
            cpu: CpuState::new(atlas, font.ligatures, &ColorScheme::default()),
            out: RowLayers::default(),
        }
    }

    /// Builds `cells` as row `row`, unselected and with no search match, into reused buffers;
    /// returns the instances built, both layers together.
    pub fn build(&mut self, cells: &[DecodedCell], row: u16) -> usize {
        self.out.clear();
        let search = RowSearch {
            current: None,
            others: &[],
        };
        build_row(
            &mut self.cpu.row_ctx(),
            cells,
            row,
            None,
            search,
            RowLink::default(),
            &mut self.out,
        );
        self.out.bg.len() + self.out.fg.len()
    }
}

#[cfg(test)]
mod tests;
