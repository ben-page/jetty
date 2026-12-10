//! The schema half: the settings, their defaults and validation, key
//! bindings, profiles, color schemes, notifications, the settings dialog's
//! catalogue, the pure parse of a file's text and the pure edit of it
//! ([`edit_text`]). Shared by both sides. It names no file system, thread,
//! clock, environment or watcher item (the crate's `layering` test checks
//! it); the I/O half ([`crate::io`]) reads, watches and writes the file.

mod catalogue;
mod edit;
mod keys;
mod links;
mod notifications;
mod panes;
mod profiles;
mod schemes;
mod selection;
mod settings;

pub use catalogue::{Applies, Category, Entry, Kind, entries, entry};
#[cfg(test)]
pub(crate) use edit::COMMENTED;
#[cfg(test)]
pub(crate) use edit::test_support;
pub use edit::{SettingChange, SettingEdit, SettingValue, edit_text};
pub use keys::{Action, Chord, bindings, default_bindings, parse_chord};
pub use links::LinksSettings;
pub use notifications::{NotificationSettings, NotifyWhen, TraySettings};
pub use panes::{DEFAULT_UNFOCUSED_DIM, PaneSettings};
pub use profiles::{
    MAX_PROFILE_AGENT, MAX_PROFILE_ARGS, MAX_PROFILE_ENV, MAX_PROFILE_TEXT, Profile, ProfileCwd,
    ProfileSplit, default_profiles, profile_bindings,
};
pub use schemes::{SCHEME_NAMES, scheme};
pub use selection::{DEFAULT_WORD_CHARS, MAX_WORD_CHARS_BYTES, SelectionSettings};
pub(crate) use settings::parse;
pub use settings::{
    ACTIVITY_PANEL_WIDTH_MAX, ACTIVITY_PANEL_WIDTH_MIN, ActivityPanelSettings, ColorScheme,
    CursorSettings, CursorStyle, FontSettings, GpuSettings, KeyOverrides, KeyboardSettings, Loaded,
    MAX_FONT_FALLBACK_BYTES, MAX_FONT_FALLBACKS, MenuSettings, NewTerminal, OverviewSettings,
    PanelSide, PowerPreference, Rgb, RowLayout, Settings, ShellIntegrationSettings, StatusSettings,
    TabPosition, TabSettings, TabStyle, WindowMode, WindowSettings, WorkspaceSettings,
};
