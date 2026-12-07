//! Jetty settings: the TOML config file, validation, live reload and key bindings.
//!
//! This is a leaf crate shared by the server (`shell`, `scrollback_lines`) and
//! the client (fonts, colors, tab style, bindings). It has no GUI dependency;
//! key names in a [`Chord`] are plain strings that the client maps to its own
//! key type.
#![forbid(unsafe_code)]

mod keys;
mod profiles;
mod settings;
mod watch;
mod write;

pub use keys::{Action, Chord, bindings, default_bindings, parse_chord};
pub use profiles::{Profile, ProfileCwd, default_profiles, profile_bindings};
pub use settings::{
    ColorScheme, ConfigError, FontSettings, KeyOverrides, Rgb, Settings, ShellIntegrationSettings,
    TabSettings, TabStyle, load,
};
pub use watch::{Watcher, watch};
pub use write::{SettingChange, write_setting};
