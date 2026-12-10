//! The CPU half of a window's renderer: the atlas and the drawing settings every terminal shares,
//! built without a GPU device.

use crate::atlas::{Atlas, CellMetrics, FontFamilies};
use crate::color::Palette;
use crate::grid::{RowCtx, cursor_shape_of};
use crate::ligature::LigaturePlanner;
use jetty_config::{ColorScheme, CursorStyle, FontSettings};
use jetty_protocol::CursorShape;

/// The atlas, palette, cursor shape, opacity and ligature planner of one window, and the epoch
/// that tells renderers when instances they built from these went stale.
pub(crate) struct CpuState {
    atlas: Atlas,
    palette: Palette,
    /// The shape drawn for a cursor the program left unset.
    cursor_shape: CursorShape,
    /// How opaque the default background is, 0.0 to 1.0.
    opacity: f32,
    /// The ligature planner while `[font] ligatures` is on.
    ligatures: Option<LigaturePlanner>,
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
            cursor_shape: CursorShape::Block,
            opacity: 1.0,
            ligatures: ligatures.then(LigaturePlanner::new),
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
        let palette = Palette::new(c);
        if palette != self.palette {
            self.palette = palette;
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

    pub(crate) fn cursor_shape(&self) -> CursorShape {
        self.cursor_shape
    }

    pub(crate) fn opacity(&self) -> f32 {
        self.opacity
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

#[cfg(test)]
mod tests;
