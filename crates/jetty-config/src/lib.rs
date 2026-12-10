//! Jetty settings: the TOML config file, validation, live reload and key bindings.
//!
//! This is a leaf crate shared by the server (`shell`, `scrollback_lines`) and
//! the client (fonts, colors, tab style, bindings). It has no GUI dependency;
//! key names in a [`Chord`] are plain strings that the client maps to its own
//! key type.
#![forbid(unsafe_code)]

mod catalogue;
mod keys;
mod notifications;
mod profiles;
mod schemes;
mod settings;
mod watch;
mod write;

pub use catalogue::{Applies, Category, Entry, Kind, entries, entry};
pub use keys::{Action, Chord, bindings, default_bindings, parse_chord};
pub use notifications::{NotificationSettings, NotifyWhen, TraySettings};
pub use profiles::{
    MAX_PROFILE_AGENT, MAX_PROFILE_ARGS, MAX_PROFILE_ENV, MAX_PROFILE_TEXT, Profile, ProfileCwd,
    default_profiles, profile_bindings,
};
pub use schemes::{SCHEME_NAMES, scheme};
pub use settings::{
    ACTIVITY_PANEL_WIDTH_MAX, ACTIVITY_PANEL_WIDTH_MIN, ActivityPanelSettings, ColorScheme,
    ConfigError, CursorSettings, CursorStyle, FontSettings, KeyOverrides, KeyboardSettings, Loaded,
    MAX_FONT_FALLBACK_BYTES, MAX_FONT_FALLBACKS, MenuSettings, NewTerminal, OverviewSettings,
    PanelSide, Rgb, RowLayout, Settings, ShellIntegrationSettings, StatusSettings, TabPosition,
    TabSettings, TabStyle, WindowMode, WindowSettings, WorkspaceSettings, load,
};
pub use watch::{Watcher, watch};
pub use write::{
    SettingChange, SettingEdit, SettingValue, edit_text, write_setting, write_settings,
};
