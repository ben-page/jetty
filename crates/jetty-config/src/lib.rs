//! Jetty settings: the TOML config file, validation, live reload and key bindings.
//!
//! This is a leaf crate shared by the server (`shell`, `scrollback_lines`) and
//! the client (fonts, colors, tab style, bindings). It has no GUI dependency;
//! key names in a [`Chord`] are plain strings that the client maps to its own
//! key type.
//!
//! It has two halves. [`schema`] is pure: the settings, their validation, key
//! bindings, profiles, schemes, the settings dialog's catalogue and the pure
//! edit of the file's text. [`io`] is the only half that touches the disk: it
//! loads, watches and writes the file. [`ConfigError`] is shared by both.
//! Every item is also at the crate root.
#![forbid(unsafe_code)]

#[cfg(test)]
mod layering;

mod error;
pub mod io;
pub mod schema;

pub use error::{ConfigError, WatchError};
pub use io::{Watcher, load, watch, watch_changes, write_setting, write_settings};
pub use schema::{
    ACTIVITY_PANEL_WIDTH_MAX, ACTIVITY_PANEL_WIDTH_MIN, Action, ActivityPanelSettings, Applies,
    Category, Chord, ColorScheme, CursorSettings, CursorStyle, DEFAULT_UNFOCUSED_DIM,
    DEFAULT_WORD_CHARS, Entry, FontSettings, GpuSettings, KeyOverrides, KeyboardSettings, Kind,
    LinksSettings, Loaded, MAX_FONT_FALLBACK_BYTES, MAX_FONT_FALLBACKS, MAX_PROFILE_AGENT,
    MAX_PROFILE_ARGS, MAX_PROFILE_ENV, MAX_PROFILE_TEXT, MAX_WORD_CHARS_BYTES, MenuSettings,
    NewTerminal, NotificationSettings, NotifyWhen, OverviewSettings, PaneSettings, PanelSide,
    PowerPreference, Profile, ProfileCwd, ProfileSplit, Rgb, RowLayout, SCHEME_NAMES,
    SelectionSettings, SettingChange, SettingEdit, SettingValue, Settings,
    ShellIntegrationSettings, StatusSettings, TabPosition, TabSettings, TabStyle, TraySettings,
    WindowMode, WindowSettings, WorkspaceSettings, bindings, default_bindings, default_profiles,
    edit_text, entries, entry, parse_chord, profile_bindings, scheme,
};
