//! Notification rules and the tray switch.

use serde::{Deserialize, Serialize};

/// When a notification may show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NotifyWhen {
    /// Only while no Jetty window has focus.
    #[default]
    Unfocused,
    /// Whether or not a window has focus.
    Always,
}

/// Which attention changes notify (`[notifications]`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
#[allow(clippy::struct_excessive_bools)] // independent switches, one per attention state (the file format)
pub struct NotificationSettings {
    /// Master switch. Default `true`.
    pub enabled: bool,
    /// When a notification may show. Default [`NotifyWhen::Unfocused`].
    pub when: NotifyWhen,
    /// Notify when a terminal needs you. Default `true`.
    pub needs_you: bool,
    /// Notify when a terminal's command failed. Default `true`.
    pub failed: bool,
    /// Notify when a terminal is done. Default `true`.
    pub done: bool,
    /// Notify when a terminal has gone quiet. Default `false`.
    pub gone_quiet: bool,
    /// Notify when a terminal starts working. Default `false`.
    pub working: bool,
    /// Notify when a terminal has new output. Default `false`.
    pub new_output: bool,
    /// Forward notifications that programs raise (OSC 9, 99 and 777).
    /// Default `true`.
    pub program: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            when: NotifyWhen::Unfocused,
            needs_you: true,
            failed: true,
            done: true,
            gone_quiet: false,
            working: false,
            new_output: false,
            program: true,
        }
    }
}

/// The tray icon (`[tray]`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct TraySettings {
    /// Whether the tray icon runs. Default `true`.
    pub enabled: bool,
}

impl Default for TraySettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}
