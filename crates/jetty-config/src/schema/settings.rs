//! Settings types, defaults, parsing and validation.
//!
//! The internal `Problem` a rule finds is in `problem`; [`Rgb`] and
//! [`ColorScheme`] in `color`; each table, its check, the root [`Settings`]
//! and the whole-file rules in `sections`; the pure `parse` of a file's text
//! in `parse`. The file's [`load`](crate::load) is the I/O half's.

mod color;
mod parse;
mod problem;
mod sections;
#[cfg(test)]
mod tests;

pub use color::{ColorScheme, Rgb};
pub use parse::Loaded;
pub(crate) use parse::{line_col, parse};
pub(crate) use problem::Problem;
#[cfg(test)]
pub(crate) use sections::DEFAULT_EMOJI_FONT;
pub use sections::{
    ACTIVITY_PANEL_WIDTH_MAX, ACTIVITY_PANEL_WIDTH_MIN, ActivityPanelSettings, CursorSettings,
    CursorStyle, FontSettings, GpuSettings, KeyOverrides, KeyboardSettings,
    MAX_FONT_FALLBACK_BYTES, MAX_FONT_FALLBACKS, MenuSettings, NewTerminal, OverviewSettings,
    PanelSide, PowerPreference, RowLayout, Settings, ShellIntegrationSettings, StatusSettings,
    TabPosition, TabSettings, TabStyle, WindowMode, WindowSettings, WorkspaceSettings,
};
pub(crate) use sections::{
    MAX_FONT_SIZE, MAX_OPACITY, MAX_SCROLLBACK, MAX_STATUS_SECS, MIN_FONT_SIZE, MIN_OPACITY,
    emoji_font_or_default, family_or_default, spelling,
};
