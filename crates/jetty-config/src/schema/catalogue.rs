//! The settings catalogue: one [`Entry`] per single-value setting, in the
//! order the settings dialog shows them.
//!
//! Each entry knows its key, where and how the dialog shows it, when a change
//! applies, and how to read and write it on a [`Settings`]. Lists and maps
//! (`font.fallbacks`, `shell`, `[keys]`, `[[profiles]]`) have no entry: the
//! dialog points to `config.toml` for them. Adding a setting is one entry; the
//! tests check every entry against the loader and `docs/user/settings.md`.

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::schema::edit::{SettingEdit, SettingValue};
use crate::schema::panes::{MAX_UNFOCUSED_DIM, MIN_UNFOCUSED_DIM};
use crate::schema::schemes;
use crate::schema::selection::MAX_WORD_CHARS_BYTES;
use crate::schema::settings::{
    ACTIVITY_PANEL_WIDTH_MAX, ACTIVITY_PANEL_WIDTH_MIN, MAX_FONT_SIZE, MAX_OPACITY, MAX_SCROLLBACK,
    MAX_STATUS_SECS, MIN_FONT_SIZE, MIN_OPACITY, Settings, emoji_font_or_default,
    family_or_default, spelling,
};

/// A page of the settings dialog.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    /// Colours, fonts, cursor and opacity.
    Appearance,
    /// What a terminal starts with and keeps.
    Terminal,
    /// The tab bar, where new terminals open, the Overview, and the GPU a
    /// window asks for.
    TabsAndWindows,
    /// How windows show workspaces.
    Workspaces,
    /// Menu keys, input methods and the keyboard protocol.
    Keyboard,
    /// The profile list (no entries: the dialog draws the list).
    Profiles,
    /// The activity panel and the status thresholds.
    Agents,
    /// Notifications and the tray icon.
    Notifications,
}

impl Category {
    /// Every category, in the dialog's order.
    pub const ALL: &[Self] = &[
        Self::Appearance,
        Self::Terminal,
        Self::TabsAndWindows,
        Self::Workspaces,
        Self::Keyboard,
        Self::Profiles,
        Self::Agents,
        Self::Notifications,
    ];

    /// The name the dialog shows.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Terminal => "Terminal",
            Self::TabsAndWindows => "Tabs & Windows",
            Self::Workspaces => "Workspaces",
            Self::Keyboard => "Keyboard",
            Self::Profiles => "Profiles",
            Self::Agents => "Agents",
            Self::Notifications => "Notifications",
        }
    }
}

/// When a change to a setting takes effect.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Applies {
    /// At once, everywhere.
    Now,
    /// In terminals started after the change.
    NewTerminals,
    /// In windows opened after the change.
    NewWindows,
    /// After Jetty restarts.
    Restart,
}

/// The kind of value a setting holds, and so the control that edits it.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// On or off: [`SettingValue::Bool`].
    Switch,
    /// One of a fixed set, each `(file value, display name)`:
    /// [`SettingValue::Str`].
    Choice(&'static [(&'static str, &'static str)]),
    /// A whole number in `min..=max`: [`SettingValue::Int`].
    Int {
        /// Smallest value the loader accepts.
        min: i64,
        /// Largest value the loader accepts.
        max: i64,
        /// One step of the control.
        step: i64,
        /// The unit shown after the number.
        unit: &'static str,
    },
    /// A number in `min..=max`: [`SettingValue::Float`].
    Float {
        /// Smallest value the loader accepts.
        min: f64,
        /// Largest value the loader accepts.
        max: f64,
        /// One step of the control.
        step: f64,
        /// Shown as a percentage (1.0 is 100%).
        percent: bool,
    },
    /// A font family name: [`SettingValue::Str`]; empty means the default.
    Font {
        /// Offer monospace families only.
        monospace: bool,
    },
    /// The name of a profile: [`SettingValue::Str`]; empty means the first
    /// profile.
    Profile,
    /// Free text: [`SettingValue::Str`], at most `max_bytes` bytes.
    Text {
        /// Longest value the loader accepts, in bytes.
        max_bytes: usize,
    },
}

/// One single-value setting.
#[non_exhaustive]
#[derive(Debug)]
pub struct Entry {
    /// The dotted TOML path: `"scrollback_lines"` or `"font.size_px"`.
    pub key: &'static str,
    /// The dialog page it is on.
    pub category: Category,
    /// Its name in the dialog.
    pub label: &'static str,
    /// One short line under the label.
    pub hint: Option<&'static str>,
    /// Its value's kind.
    pub kind: Kind,
    /// When a change takes effect.
    pub applies: Applies,
    /// Whether the dialog shows a draft value in its window before Save.
    pub previews: bool,
    read: fn(&Settings) -> SettingValue,
    write: fn(&mut Settings, &SettingValue),
}

impl Entry {
    /// The setting's value in `s`.
    #[must_use]
    pub fn read(&self, s: &Settings) -> SettingValue {
        (self.read)(s)
    }

    /// Sets the setting in `s` to `v`. A value of the wrong variant, or one
    /// the field cannot hold (an unknown choice, a negative count), changes
    /// nothing. Ranges are not checked here: the loader checks them on Save.
    pub fn write(&self, s: &mut Settings, v: &SettingValue) {
        (self.write)(s, v);
    }

    /// The file edit that saves `v`. For [`Kind::Font`] and [`Kind::Profile`],
    /// an empty string removes the key, so the default applies.
    #[must_use]
    pub fn edit(&self, v: &SettingValue) -> SettingEdit {
        let empty_is_default = matches!(self.kind, Kind::Font { .. } | Kind::Profile)
            && matches!(v, SettingValue::Str(s) if s.is_empty());
        SettingEdit {
            key: self.key,
            value: (!empty_is_default).then(|| v.clone()),
        }
    }
}

/// Every entry, in the dialog's order: by category, then within a page.
#[must_use]
pub fn entries() -> &'static [Entry] {
    ENTRIES
}

/// The entry for a dotted key, if it has one.
#[must_use]
pub fn entry(key: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|e| e.key == key)
}

fn set_bool(field: &mut bool, v: &SettingValue) {
    if let SettingValue::Bool(b) = v {
        *field = *b;
    }
}

/// A choice field's file value: its [`spelling`].
fn choice<T: Serialize>(field: T) -> SettingValue {
    SettingValue::Str(spelling(field))
}

/// Sets a choice field from its file value, through the loader's own parsing.
fn set_choice<T: DeserializeOwned>(field: &mut T, v: &SettingValue) {
    if let SettingValue::Str(s) = v
        && let Ok(value) = toml::Value::String(s.clone()).try_into()
    {
        *field = value;
    }
}

fn int<T: TryInto<i64>>(field: T) -> SettingValue {
    SettingValue::Int(field.try_into().unwrap_or(i64::MAX))
}

fn set_int<T: TryFrom<i64>>(field: &mut T, v: &SettingValue) {
    if let SettingValue::Int(i) = v
        && let Ok(n) = T::try_from(*i)
    {
        *field = n;
    }
}

#[allow(clippy::cast_possible_truncation)] // the field is f32; the loader checks the range
fn set_f32(field: &mut f32, v: &SettingValue) {
    if let SettingValue::Float(f) = v {
        *field = *f as f32;
    }
}

/// An optional name; `None` reads as empty.
fn name_or_none(field: Option<&String>) -> SettingValue {
    SettingValue::Str(field.cloned().unwrap_or_default())
}

/// Sets an optional name; empty sets `None`.
fn set_name_or_none(field: &mut Option<String>, v: &SettingValue) {
    if let SettingValue::Str(s) = v {
        *field = (!s.is_empty()).then(|| s.clone());
    }
}

#[allow(clippy::cast_possible_wrap)] // 1,000,000 fits an i64
const SCROLLBACK_MAX: i64 = MAX_SCROLLBACK as i64;

const STATUS_SECS: Kind = Kind::Int {
    min: 1,
    max: MAX_STATUS_SECS as i64,
    step: 1,
    unit: "s",
};

/// Display names for [`crate::SCHEME_NAMES`], in its order.
const SCHEMES: &[(&str, &str)] = &[
    ("crisp-dark", "Crisp Dark"),
    ("crisp-light", "Crisp Light"),
    ("jetty-dark", "Jetty Dark"),
    ("solarized-dark", "Solarized Dark"),
    ("solarized-light", "Solarized Light"),
    ("gruvbox-dark", "Gruvbox Dark"),
];

static ENTRIES: &[Entry] = &[
    // Appearance
    Entry {
        key: "colors.scheme",
        category: Category::Appearance,
        label: "Colour scheme",
        hint: None,
        kind: Kind::Choice(SCHEMES),
        applies: Applies::Now,
        previews: true,
        read: |s| SettingValue::Str(s.colors.name().to_owned()),
        // The whole scheme, so preview and Save see its colours.
        write: |s, v| {
            if let SettingValue::Str(name) = v
                && let Some(scheme) = schemes::scheme(name)
            {
                s.colors = scheme;
            }
        },
    },
    Entry {
        key: "font.family",
        category: Category::Appearance,
        label: "Font",
        hint: Some("Empty asks for the system's monospace font, else Noto Sans Mono"),
        kind: Kind::Font { monospace: true },
        applies: Applies::Now,
        previews: true,
        read: |s| name_or_none(s.font.family.as_ref()),
        write: |s, v| {
            if let SettingValue::Str(name) = v {
                s.font.family = family_or_default(name);
            }
        },
    },
    Entry {
        key: "font.size_px",
        category: Category::Appearance,
        label: "Font size",
        hint: Some("In pixels"),
        kind: Kind::Float {
            min: MIN_FONT_SIZE,
            max: MAX_FONT_SIZE,
            step: 0.5,
            percent: false,
        },
        applies: Applies::Now,
        previews: true,
        read: |s| SettingValue::from_f32(s.font.size_px),
        write: |s, v| set_f32(&mut s.font.size_px, v),
    },
    Entry {
        key: "font.ligatures",
        category: Category::Appearance,
        label: "Ligatures",
        hint: Some("Joins punctuation such as -> and != when the font has a ligature"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: true,
        read: |s| SettingValue::Bool(s.font.ligatures),
        write: |s, v| set_bool(&mut s.font.ligatures, v),
    },
    Entry {
        key: "emoji_font",
        category: Category::Appearance,
        label: "Emoji font",
        hint: Some("Empty uses Noto Color Emoji"),
        kind: Kind::Font { monospace: false },
        applies: Applies::Now,
        previews: true,
        read: |s| SettingValue::Str(s.emoji_font.clone()),
        write: |s, v| {
            if let SettingValue::Str(name) = v {
                s.emoji_font = emoji_font_or_default(name.clone());
            }
        },
    },
    Entry {
        key: "cursor.style",
        category: Category::Appearance,
        label: "Cursor shape",
        hint: Some("Until the program in the terminal chooses its own"),
        kind: Kind::Choice(&[
            ("block", "Block"),
            ("beam", "Beam"),
            ("underline", "Underline"),
        ]),
        applies: Applies::Now,
        previews: true,
        read: |s| choice(s.cursor.style),
        write: |s, v| set_choice(&mut s.cursor.style, v),
    },
    Entry {
        key: "window.opacity",
        category: Category::Appearance,
        label: "Background opacity",
        hint: Some(
            "Needs a compositor with transparency; a window opened at 100% stays opaque until reopened",
        ),
        kind: Kind::Float {
            min: MIN_OPACITY,
            max: MAX_OPACITY,
            step: 0.05,
            percent: true,
        },
        applies: Applies::Now,
        previews: true,
        read: |s| SettingValue::from_f32(s.window.opacity),
        write: |s, v| set_f32(&mut s.window.opacity, v),
    },
    Entry {
        key: "panes.unfocused_dim",
        category: Category::Appearance,
        label: "Dim unfocused panes",
        hint: Some("With panes split, how far the ones without the keyboard fade; 0% turns it off"),
        kind: Kind::Float {
            min: MIN_UNFOCUSED_DIM,
            max: MAX_UNFOCUSED_DIM,
            step: 0.05,
            percent: true,
        },
        applies: Applies::Now,
        previews: true,
        read: |s| SettingValue::from_f32(s.panes.unfocused_dim),
        write: |s, v| set_f32(&mut s.panes.unfocused_dim, v),
    },
    // Terminal
    Entry {
        key: "default_profile",
        category: Category::Terminal,
        label: "Default profile",
        hint: Some("The profile New Tab starts"),
        kind: Kind::Profile,
        applies: Applies::Now,
        previews: false,
        read: |s| name_or_none(s.default_profile.as_ref()),
        write: |s, v| set_name_or_none(&mut s.default_profile, v),
    },
    Entry {
        key: "scrollback_lines",
        category: Category::Terminal,
        label: "Scrollback",
        hint: Some("History kept per terminal"),
        kind: Kind::Int {
            min: 0,
            max: SCROLLBACK_MAX,
            step: 1000,
            unit: "lines",
        },
        applies: Applies::NewTerminals,
        previews: false,
        read: |s| int(s.scrollback_lines),
        write: |s, v| set_int(&mut s.scrollback_lines, v),
    },
    Entry {
        key: "selection.word_chars",
        category: Category::Terminal,
        label: "Word characters",
        hint: Some("Besides letters and digits, what a double-click word takes in"),
        kind: Kind::Text {
            max_bytes: MAX_WORD_CHARS_BYTES,
        },
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Str(s.selection.word_chars.clone()),
        write: |s, v| {
            if let SettingValue::Str(chars) = v {
                s.selection.word_chars.clone_from(chars);
            }
        },
    },
    Entry {
        key: "shell_integration.enabled",
        category: Category::Terminal,
        label: "Shell integration",
        hint: Some("Shells report prompts, commands and folders to Jetty"),
        kind: Kind::Switch,
        applies: Applies::NewTerminals,
        previews: false,
        read: |s| SettingValue::Bool(s.shell_integration.enabled),
        write: |s, v| set_bool(&mut s.shell_integration.enabled, v),
    },
    // Tabs & Windows
    Entry {
        key: "tabs.style",
        category: Category::TabsAndWindows,
        label: "Tab style",
        hint: Some("When tabs don't fit: wrap onto more rows, or scroll"),
        kind: Kind::Choice(&[("wrap", "Wrap"), ("scroll", "Scroll")]),
        applies: Applies::Now,
        previews: true,
        read: |s| choice(s.tabs.style),
        write: |s, v| set_choice(&mut s.tabs.style, v),
    },
    Entry {
        key: "tabs.position",
        category: Category::TabsAndWindows,
        label: "Tab position",
        hint: None,
        kind: Kind::Choice(&[("top", "Top"), ("bottom", "Bottom")]),
        applies: Applies::Now,
        previews: true,
        read: |s| choice(s.tabs.position),
        write: |s, v| set_choice(&mut s.tabs.position, v),
    },
    Entry {
        key: "new_terminal",
        category: Category::TabsAndWindows,
        label: "New Tab opens in",
        hint: Some("Where New Tab starts a terminal"),
        kind: Kind::Choice(&[("tab", "A tab"), ("window", "A new window")]),
        applies: Applies::Now,
        previews: false,
        read: |s| choice(s.new_terminal),
        write: |s, v| set_choice(&mut s.new_terminal, v),
    },
    Entry {
        key: "overview.rows",
        category: Category::TabsAndWindows,
        label: "Overview rows",
        hint: Some("Auto uses one line when the list is wide enough"),
        kind: Kind::Choice(&[
            ("auto", "Auto"),
            ("one-line", "One line"),
            ("two-line", "Two lines"),
        ]),
        applies: Applies::Now,
        previews: true,
        read: |s| choice(s.overview.rows),
        write: |s, v| set_choice(&mut s.overview.rows, v),
    },
    Entry {
        key: "gpu.power_preference",
        category: Category::TabsAndWindows,
        label: "GPU",
        hint: Some(
            "Which GPU a window asks for; WGPU_POWER_PREF in a window's environment overrides it",
        ),
        kind: Kind::Choice(&[
            ("low", "Low power"),
            ("high", "High performance"),
            ("none", "No preference"),
        ]),
        applies: Applies::NewWindows,
        previews: false,
        read: |s| choice(s.gpu.power_preference),
        write: |s, v| set_choice(&mut s.gpu.power_preference, v),
    },
    // Workspaces
    Entry {
        key: "workspaces.window_mode",
        category: Category::Workspaces,
        label: "Window mode",
        hint: Some(
            "One workspace per window, a window that switches between workspaces, or one window only",
        ),
        kind: Kind::Choice(&[
            ("window", "Window"),
            ("switcher", "Switcher"),
            ("single", "Single window"),
        ]),
        applies: Applies::Now,
        previews: false,
        read: |s| choice(s.workspaces.window_mode),
        write: |s, v| set_choice(&mut s.workspaces.window_mode, v),
    },
    Entry {
        key: "workspaces.auto_per_repo",
        category: Category::Workspaces,
        label: "A workspace per repository",
        hint: Some("New tabs go to their repository's workspace"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Bool(s.workspaces.auto_per_repo),
        write: |s, v| set_bool(&mut s.workspaces.auto_per_repo, v),
    },
    // Keyboard
    Entry {
        key: "menus.alt_tap",
        category: Category::Keyboard,
        label: "Tap Alt for menu mode",
        hint: Some("A lone Alt tap enters menu mode"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Bool(s.menus.alt_tap),
        write: |s, v| set_bool(&mut s.menus.alt_tap, v),
    },
    Entry {
        key: "menus.alt_letters",
        category: Category::Keyboard,
        label: "Alt+letter opens menus",
        hint: Some("Off: Alt+letter goes to the terminal"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Bool(s.menus.alt_letters),
        write: |s, v| set_bool(&mut s.menus.alt_letters, v),
    },
    Entry {
        key: "keyboard.ime",
        category: Category::Keyboard,
        label: "Input methods",
        hint: Some("Off: no input method composes in terminals"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Bool(s.keyboard.ime),
        write: |s, v| set_bool(&mut s.keyboard.ime, v),
    },
    Entry {
        key: "keyboard.kitty_protocol",
        category: Category::Keyboard,
        label: "Kitty keyboard protocol",
        hint: Some("Off: programs get the old key encoding"),
        kind: Kind::Switch,
        applies: Applies::NewTerminals,
        previews: false,
        read: |s| SettingValue::Bool(s.keyboard.kitty_protocol),
        write: |s, v| set_bool(&mut s.keyboard.kitty_protocol, v),
    },
    // Agents
    Entry {
        key: "activity_panel.side",
        category: Category::Agents,
        label: "Activity panel side",
        hint: None,
        kind: Kind::Choice(&[("left", "Left"), ("right", "Right")]),
        applies: Applies::Now,
        previews: true,
        read: |s| choice(s.activity_panel.side),
        write: |s, v| set_choice(&mut s.activity_panel.side, v),
    },
    Entry {
        key: "activity_panel.width_px",
        category: Category::Agents,
        label: "Activity panel width",
        hint: Some("In points; dragging the panel's edge also sets it"),
        kind: Kind::Float {
            min: ACTIVITY_PANEL_WIDTH_MIN as f64,
            max: ACTIVITY_PANEL_WIDTH_MAX as f64,
            step: 10.0,
            percent: false,
        },
        applies: Applies::Now,
        previews: true,
        read: |s| SettingValue::from_f32(s.activity_panel.width_px),
        write: |s, v| set_f32(&mut s.activity_panel.width_px, v),
    },
    Entry {
        key: "activity_panel.open_for_agents",
        category: Category::Agents,
        label: "Open the panel for agents",
        hint: Some("The panel opens by itself for a detected agent, at its first command"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Bool(s.activity_panel.open_for_agents),
        write: |s, v| set_bool(&mut s.activity_panel.open_for_agents, v),
    },
    Entry {
        key: "status.long_running_secs",
        category: Category::Agents,
        label: "Working after",
        hint: Some("A foreground command running this long counts as Working"),
        kind: STATUS_SECS,
        applies: Applies::Now,
        previews: false,
        read: |s| int(s.status.long_running_secs),
        write: |s, v| set_int(&mut s.status.long_running_secs, v),
    },
    Entry {
        key: "status.quiet_after_secs",
        category: Category::Agents,
        label: "Gone quiet after",
        hint: Some("Silence this long after busy output counts as Gone quiet"),
        kind: STATUS_SECS,
        applies: Applies::Now,
        previews: false,
        read: |s| int(s.status.quiet_after_secs),
        write: |s, v| set_int(&mut s.status.quiet_after_secs, v),
    },
    Entry {
        key: "status.busy_min_secs",
        category: Category::Agents,
        label: "Busy for at least",
        hint: Some("Output must flow this long before silence counts"),
        kind: STATUS_SECS,
        applies: Applies::Now,
        previews: false,
        read: |s| int(s.status.busy_min_secs),
        write: |s, v| set_int(&mut s.status.busy_min_secs, v),
    },
    // Notifications
    Entry {
        key: "notifications.enabled",
        category: Category::Notifications,
        label: "Notifications",
        hint: Some("Off: no notifications at all"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Bool(s.notifications.enabled),
        write: |s, v| set_bool(&mut s.notifications.enabled, v),
    },
    Entry {
        key: "notifications.when",
        category: Category::Notifications,
        label: "When to notify",
        hint: Some("Unfocused: only while no Jetty window has focus"),
        kind: Kind::Choice(&[("unfocused", "Unfocused"), ("always", "Always")]),
        applies: Applies::Now,
        previews: false,
        read: |s| choice(s.notifications.when),
        write: |s, v| set_choice(&mut s.notifications.when, v),
    },
    Entry {
        key: "notifications.needs_you",
        category: Category::Notifications,
        label: "Needs you",
        hint: Some("A terminal needs you"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Bool(s.notifications.needs_you),
        write: |s, v| set_bool(&mut s.notifications.needs_you, v),
    },
    Entry {
        key: "notifications.failed",
        category: Category::Notifications,
        label: "Failed",
        hint: Some("A terminal's command failed"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Bool(s.notifications.failed),
        write: |s, v| set_bool(&mut s.notifications.failed, v),
    },
    Entry {
        key: "notifications.done",
        category: Category::Notifications,
        label: "Done",
        hint: Some("A terminal is done"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Bool(s.notifications.done),
        write: |s, v| set_bool(&mut s.notifications.done, v),
    },
    Entry {
        key: "notifications.program",
        category: Category::Notifications,
        label: "Program notifications",
        hint: Some("Notifications a program in a terminal raises itself"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Bool(s.notifications.program),
        write: |s, v| set_bool(&mut s.notifications.program, v),
    },
    Entry {
        key: "notifications.gone_quiet",
        category: Category::Notifications,
        label: "Gone quiet",
        hint: Some("A terminal went silent after busy output"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Bool(s.notifications.gone_quiet),
        write: |s, v| set_bool(&mut s.notifications.gone_quiet, v),
    },
    Entry {
        key: "notifications.working",
        category: Category::Notifications,
        label: "Working",
        hint: Some("A terminal started working"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Bool(s.notifications.working),
        write: |s, v| set_bool(&mut s.notifications.working, v),
    },
    Entry {
        key: "notifications.new_output",
        category: Category::Notifications,
        label: "New output",
        hint: Some("A terminal has new output"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Bool(s.notifications.new_output),
        write: |s, v| set_bool(&mut s.notifications.new_output, v),
    },
    Entry {
        key: "tray.enabled",
        category: Category::Notifications,
        label: "Tray icon",
        hint: Some("Carries the count of terminals that need you"),
        kind: Kind::Switch,
        applies: Applies::Now,
        previews: false,
        read: |s| SettingValue::Bool(s.tray.enabled),
        write: |s, v| set_bool(&mut s.tray.enabled, v),
    },
];

#[cfg(test)]
mod tests;
