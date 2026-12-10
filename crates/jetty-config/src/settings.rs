//! Settings types, defaults, loading and validation.
//!
//! [`ConfigError`] and the internal `Problem` a rule finds are in `error`;
//! [`Rgb`] and [`ColorScheme`] in `color`; each table, its check, the root
//! [`Settings`] and the whole-file rules in `sections`; the pure `parse` and
//! the file's [`load`] in `load`.

mod color;
mod error;
mod load;
mod sections;
#[cfg(test)]
mod tests;

pub use color::{ColorScheme, Rgb};
pub use error::ConfigError;
pub(crate) use error::Problem;
#[cfg(test)]
pub(crate) use load::load_strict;
pub use load::{Loaded, load};
pub(crate) use load::{line_col, parse};
#[cfg(test)]
pub(crate) use sections::DEFAULT_EMOJI_FONT;
pub use sections::{
    ACTIVITY_PANEL_WIDTH_MAX, ACTIVITY_PANEL_WIDTH_MIN, ActivityPanelSettings, CursorSettings,
    CursorStyle, FontSettings, KeyOverrides, KeyboardSettings, MAX_FONT_FALLBACK_BYTES,
    MAX_FONT_FALLBACKS, MenuSettings, NewTerminal, OverviewSettings, PanelSide, RowLayout,
    Settings, ShellIntegrationSettings, StatusSettings, TabPosition, TabSettings, TabStyle,
    WindowMode, WindowSettings, WorkspaceSettings,
};
pub(crate) use sections::{
    MAX_FONT_SIZE, MAX_OPACITY, MAX_SCROLLBACK, MAX_STATUS_SECS, MIN_FONT_SIZE, MIN_OPACITY,
    emoji_font_or_default, family_or_default, spelling,
};
