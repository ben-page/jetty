//! Settings types, defaults, loading and validation.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::keys;
use crate::notifications::{NotificationSettings, TraySettings};
use crate::profiles::{self, Profile, default_profiles};
use crate::schemes;

/// Errors from loading, validating or watching the configuration.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigError {
    /// The file could not be read.
    #[error("{}: {source}", path.display())]
    Io {
        /// File that failed.
        path: PathBuf,
        /// Underlying error.
        source: io::Error,
    },
    /// The file is not valid TOML or does not match the settings schema.
    #[error("{}:{line}:{col}: {message}", path.display())]
    Parse {
        /// File that failed.
        path: PathBuf,
        /// 1-based line.
        line: usize,
        /// 1-based column.
        col: usize,
        /// Description of the problem.
        message: String,
    },
    /// The file parsed but a value is out of range or inconsistent.
    #[error("{}: {message}", path.display())]
    Invalid {
        /// File that failed.
        path: PathBuf,
        /// Description of the problem.
        message: String,
    },
    /// A key binding or chord is invalid.
    #[error("key binding: {0}")]
    Binding(String),
    /// The file watcher failed.
    #[error("watching {}: {source}", path.display())]
    Watch {
        /// Path being watched.
        path: PathBuf,
        /// Underlying error.
        source: notify::Error,
    },
}

/// An sRGB color, written in the file as `"#rrggbb"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }
}

impl Rgb {
    pub(crate) fn parse(s: &str) -> Result<Self, String> {
        let hex = s
            .strip_prefix('#')
            .filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| format!("invalid color {s:?}: expected \"#rrggbb\""))?;
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|e| e.to_string());
        Ok(Self(byte(0)?, byte(2)?, byte(4)?))
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// Font selection.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct FontSettings {
    /// Font family; `None` asks for "Noto Sans Mono". When that is not installed, an installed
    /// monospaced font nearest regular weight is used (a proportional font only if no monospaced
    /// font is installed).
    pub family: Option<String>,
    /// Size in pixels (4.0 to 200.0). Default 14.0.
    pub size_px: f32,
    /// Families tried in order for a cell the primary family cannot draw, before the
    /// platform's own fallback. At most [`MAX_FONT_FALLBACKS`] names, each 1 to
    /// [`MAX_FONT_FALLBACK_BYTES`] bytes with no NUL. A family that is not installed is
    /// skipped. Default empty.
    pub fallbacks: Vec<String>,
    /// Programming ligatures: runs of 2 to 16 ASCII punctuation cells with one style (`->`,
    /// `=>`, `!=`) are drawn joined when the font has a ligature for them. Default off.
    pub ligatures: bool,
}

/// The smallest `[font] size_px` the loader accepts.
pub(crate) const MIN_FONT_SIZE: f64 = 4.0;
/// The largest `[font] size_px` the loader accepts.
pub(crate) const MAX_FONT_SIZE: f64 = 200.0;

/// Most entries in [`FontSettings::fallbacks`].
pub const MAX_FONT_FALLBACKS: usize = 16;
/// Longest [`FontSettings::fallbacks`] entry, in bytes.
pub const MAX_FONT_FALLBACK_BYTES: usize = 128;

impl Default for FontSettings {
    fn default() -> Self {
        Self {
            family: None,
            size_px: 14.0,
            fallbacks: Vec::new(),
            ligatures: false,
        }
    }
}

impl FontSettings {
    /// Checks the size range and the fallback list limits.
    fn validate(&self) -> Result<(), String> {
        if !(MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(&f64::from(self.size_px)) {
            return Err(format!(
                "font.size_px {} is out of range {MIN_FONT_SIZE:?}..={MAX_FONT_SIZE:?}",
                self.size_px
            ));
        }
        if self.fallbacks.len() > MAX_FONT_FALLBACKS {
            return Err(format!(
                "font.fallbacks has {} entries; at most {MAX_FONT_FALLBACKS} are allowed",
                self.fallbacks.len()
            ));
        }
        for (i, name) in self.fallbacks.iter().enumerate() {
            if name.is_empty() {
                return Err(format!("font.fallbacks[{i}] is empty"));
            }
            if name.len() > MAX_FONT_FALLBACK_BYTES {
                return Err(format!(
                    "font.fallbacks[{i}] is longer than {MAX_FONT_FALLBACK_BYTES} bytes"
                ));
            }
            if name.contains('\0') {
                return Err(format!("font.fallbacks[{i}] contains a NUL"));
            }
        }
        Ok(())
    }
}

/// How the tab bar behaves when tabs overflow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum TabStyle {
    /// Tabs wrap onto further rows (default).
    #[default]
    Wrap,
    /// Tabs scroll horizontally.
    Scroll,
}

impl TabStyle {
    /// The value as written in the config file.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wrap => "wrap",
            Self::Scroll => "scroll",
        }
    }
}

/// Which edge of the window holds the tab bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum TabPosition {
    /// Above the panes (default).
    #[default]
    Top,
    /// Below the panes.
    Bottom,
}

impl TabPosition {
    /// The value as written in the config file.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
        }
    }
}

/// Tab bar settings.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct TabSettings {
    /// Overflow behaviour.
    pub style: TabStyle,
    /// Which edge of the window holds the bar.
    pub position: TabPosition,
}

/// Keyboard settings (`[keyboard]`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct KeyboardSettings {
    /// Whether programs in terminals may turn on the kitty keyboard protocol
    /// (`CSI > flags u`) and ask for its flags (`CSI ? u`). Off, the terminal
    /// ignores both and keys arrive as legacy xterm sequences. The server follows
    /// the file while it runs; a change applies to terminals started after it. Default true.
    pub kitty_protocol: bool,
    /// Whether the window accepts input-method (IME) composition. The client
    /// reads it and applies a change live. Default true.
    pub ime: bool,
}

impl Default for KeyboardSettings {
    fn default() -> Self {
        Self {
            kitty_protocol: true,
            ime: true,
        }
    }
}

/// The cursor's shape when the program running in the terminal chose none.
/// There is no blinking style: a blinking cursor would wake the window twice a
/// second while idle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum CursorStyle {
    /// A filled block (default).
    #[default]
    Block,
    /// A vertical bar at the cell's left edge.
    Beam,
    /// A line along the cell's bottom.
    Underline,
}

impl CursorStyle {
    /// The value as written in the config file.
    #[cfg(test)]
    fn as_str(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Beam => "beam",
            Self::Underline => "underline",
        }
    }
}

/// Cursor settings.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct CursorSettings {
    /// The shape drawn until the program sets one (a program's own choice,
    /// such as vim's beam in insert mode, wins).
    pub style: CursorStyle,
}

/// The lowest `[window] opacity`: below this the window is hard to find. An
/// `f64`, so it is exactly the file's `0.1`; the loaded `f32` is widened to
/// compare (0.1f32 widens to just above 0.1, so a file's 0.1 loads).
pub(crate) const MIN_OPACITY: f64 = 0.1;
/// The highest `[window] opacity`: fully opaque.
pub(crate) const MAX_OPACITY: f64 = 1.0;

/// Window settings.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct WindowSettings {
    /// How opaque the terminal's default background is, from 0.1 to 1.0.
    /// Cells with a background of their own, and the chrome, stay opaque.
    /// Default 1.0.
    pub opacity: f32,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self { opacity: 1.0 }
    }
}

/// How the menu bar is reached from the keyboard (D2). The `menu_mode`
/// shortcut always works; these add the Alt key's ways in.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct MenuSettings {
    /// A lone Alt tap (pressed and released with nothing else between)
    /// enters menu mode. Default `true`.
    pub alt_tap: bool,
    /// Alt plus a menu's letter opens that menu, as in desktop apps; when
    /// off, Alt+letter goes to the shell. Default `false`.
    pub alt_letters: bool,
}

impl Default for MenuSettings {
    fn default() -> Self {
        Self {
            alt_tap: true,
            alt_letters: false,
        }
    }
}

/// Shell integration (prompt marks injected into launched shells).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct ShellIntegrationSettings {
    /// Whether launched shells get integration scripts. Default `true`.
    pub enabled: bool,
}

impl Default for ShellIntegrationSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// Where "new terminal" puts the terminal it opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum NewTerminal {
    /// A new tab in the current window (default).
    #[default]
    Tab,
    /// A new window.
    Window,
}

impl NewTerminal {
    /// The value as written in the config file.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tab => "tab",
            Self::Window => "window",
        }
    }
}

/// How a window shows workspaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum WindowMode {
    /// Each window shows one workspace (default).
    #[default]
    Window,
    /// A window switches between workspaces.
    Switcher,
    /// A window switches between workspaces, and nothing opens a second
    /// window: every open switches the window used instead.
    Single,
}

impl WindowMode {
    /// The value as written in the config file.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::Switcher => "switcher",
            Self::Single => "single",
        }
    }

    /// Whether a window switches between workspaces (it has the workspace
    /// switcher): [`Switcher`](Self::Switcher) and [`Single`](Self::Single).
    #[must_use]
    pub fn switches(self) -> bool {
        match self {
            Self::Window => false,
            Self::Switcher | Self::Single => true,
        }
    }
}

/// Workspace settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkspaceSettings {
    /// How a window shows workspaces. Default [`WindowMode::Window`].
    pub window_mode: WindowMode,
    /// Whether a terminal entering a git repository gets a workspace per
    /// repository. Default `false`.
    pub auto_per_repo: bool,
}

/// Status thresholds for the attention state shown on tabs, in seconds (each
/// 1..=86,400).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct StatusSettings {
    /// A foreground command running this long counts as working. Default 10.
    pub long_running_secs: u32,
    /// Silence this long after a busy spell is "gone quiet". Default 30.
    pub quiet_after_secs: u32,
    /// Output must have flowed this long before silence counts as "gone
    /// quiet". Default 2.
    pub busy_min_secs: u32,
}

impl Default for StatusSettings {
    fn default() -> Self {
        Self {
            long_running_secs: 10,
            quiet_after_secs: 30,
            busy_min_secs: 2,
        }
    }
}

/// Largest status threshold, in seconds (one day).
pub(crate) const MAX_STATUS_SECS: u32 = 86_400;

impl StatusSettings {
    /// Each threshold is within 1..=[`MAX_STATUS_SECS`].
    fn validate(&self) -> Result<(), String> {
        for (key, v) in [
            ("long_running_secs", self.long_running_secs),
            ("quiet_after_secs", self.quiet_after_secs),
            ("busy_min_secs", self.busy_min_secs),
        ] {
            if !(1..=MAX_STATUS_SECS).contains(&v) {
                return Err(format!(
                    "status.{key} {v} is out of range 1..={MAX_STATUS_SECS}"
                ));
            }
        }
        Ok(())
    }
}

/// Which side of its terminal the activity panel sits on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum PanelSide {
    /// Left of the terminal.
    Left,
    /// Right of the terminal (default).
    #[default]
    Right,
}

/// The narrowest activity panel the loader accepts, in points.
pub const ACTIVITY_PANEL_WIDTH_MIN: f32 = 160.0;
/// The widest activity panel the loader accepts, in points.
pub const ACTIVITY_PANEL_WIDTH_MAX: f32 = 1200.0;

/// The activity panel beside agent terminals (`[activity_panel]`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct ActivityPanelSettings {
    /// Which side of the terminal it sits on. Default right.
    pub side: PanelSide,
    /// Its width in points ([`ACTIVITY_PANEL_WIDTH_MIN`]..=[`ACTIVITY_PANEL_WIDTH_MAX`]). Default 360.0.
    pub width_px: f32,
    /// Whether it opens by itself for a terminal with a detected agent.
    /// Default `true`.
    pub open_for_agents: bool,
}

impl Default for ActivityPanelSettings {
    fn default() -> Self {
        Self {
            side: PanelSide::Right,
            width_px: 360.0,
            open_for_agents: true,
        }
    }
}

impl ActivityPanelSettings {
    /// The width is within [`ACTIVITY_PANEL_WIDTH_MIN`]..=[`ACTIVITY_PANEL_WIDTH_MAX`] (which also rules out NaN).
    fn validate(&self) -> Result<(), String> {
        if !(ACTIVITY_PANEL_WIDTH_MIN..=ACTIVITY_PANEL_WIDTH_MAX).contains(&self.width_px) {
            return Err(format!(
                "activity_panel.width_px {} is out of range \
                 {ACTIVITY_PANEL_WIDTH_MIN:?}..={ACTIVITY_PANEL_WIDTH_MAX:?}",
                self.width_px
            ));
        }
        Ok(())
    }
}

/// How the Overview lays out each row (`[overview] rows`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum RowLayout {
    /// One line per row when the list is wide enough, else two (default).
    #[default]
    Auto,
    /// Always one line per row.
    OneLine,
    /// Always two lines per row.
    TwoLine,
}

/// The Overview (`[overview]`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct OverviewSettings {
    /// One- or two-line rows. Default [`RowLayout::Auto`].
    pub rows: RowLayout,
}

/// Terminal colors.
///
/// Defaults are the `crisp-dark` scheme: foreground `#dadada`, background
/// `#1b1c1f`, Crisp's 16 ANSI colors, cursor `#dadada` (same as the
/// foreground) and selection `#213546` (a muted blue that keeps text
/// readable on the default background).
///
/// In the file this is the `[colors]` table: `scheme = "<name>"` picks a
/// named scheme (see [`crate::SCHEME_NAMES`]; default `crisp-dark`). The
/// colour override keys were removed; a file that has one is rejected.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ColorScheme {
    /// The scheme's name, set only by the loader and [`crate::scheme`]; read
    /// it with [`ColorScheme::name`].
    pub(crate) name: &'static str,
    /// Default text color.
    pub foreground: Rgb,
    /// Default background color.
    pub background: Rgb,
    /// Cursor color.
    pub cursor: Rgb,
    /// Selection background color.
    pub selection: Rgb,
    /// The 16 ANSI colors (exactly 16 entries).
    pub palette: [Rgb; 16],
}

impl Default for ColorScheme {
    fn default() -> Self {
        let p = |r, g, b| Rgb(r, g, b);
        Self {
            name: "crisp-dark",
            foreground: p(0xda, 0xda, 0xda),
            background: p(0x1b, 0x1c, 0x1f),
            cursor: p(0xda, 0xda, 0xda),
            selection: p(0x21, 0x35, 0x46),
            palette: crate::schemes::CRISP_DARK_PALETTE,
        }
    }
}

impl ColorScheme {
    /// The scheme's name: always one of [`crate::SCHEME_NAMES`].
    #[must_use]
    pub fn name(&self) -> &'static str {
        self.name
    }
}

// Not derived: serde would require `'de: 'static` for the `&'static str` name.
impl<'de> Deserialize<'de> for ColorScheme {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        ColorsFile::deserialize(d)?
            .try_into()
            .map_err(serde::de::Error::custom)
    }
}

/// The `[colors]` table as written in the file. The override keys are
/// accepted only to be rejected with a message that names the key.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ColorsFile {
    scheme: Option<String>,
    foreground: Option<toml::Value>,
    background: Option<toml::Value>,
    cursor: Option<toml::Value>,
    selection: Option<toml::Value>,
    palette: Option<toml::Value>,
}

impl TryFrom<ColorsFile> for ColorScheme {
    type Error = String;

    fn try_from(f: ColorsFile) -> Result<Self, String> {
        let removed = [
            ("foreground", &f.foreground),
            ("background", &f.background),
            ("cursor", &f.cursor),
            ("selection", &f.selection),
            ("palette", &f.palette),
        ];
        if let Some((key, _)) = removed.iter().find(|(_, v)| v.is_some()) {
            return Err(format!(
                "colors.{key} was removed: colour overrides are gone; choose a `scheme`"
            ));
        }
        match f.scheme.as_deref() {
            None => Ok(Self::default()),
            Some(name) => schemes::scheme(name).ok_or_else(|| {
                format!(
                    "unknown color scheme {name:?}; available: {}",
                    schemes::SCHEME_NAMES.join(", ")
                )
            }),
        }
    }
}

/// Key binding overrides: action name (`snake_case`) to chord (e.g. `"ctrl+shift+t"`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(transparent)]
#[non_exhaustive]
pub struct KeyOverrides(pub BTreeMap<String, String>);

/// All user settings. Every field is optional in the file; missing ones take
/// their defaults, and unknown keys are errors.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct Settings {
    /// Font selection.
    pub font: FontSettings,
    /// Colors.
    pub colors: ColorScheme,
    /// Tab bar.
    pub tabs: TabSettings,
    /// Cursor.
    pub cursor: CursorSettings,
    /// Keyboard (`[keyboard]`).
    pub keyboard: KeyboardSettings,
    /// Scrollback history per terminal (at most 1,000,000). Default 10,000.
    pub scrollback_lines: usize,
    /// Emoji font family. Default `Noto Color Emoji`.
    pub emoji_font: String,
    /// Key binding overrides.
    pub keys: KeyOverrides,
    /// Program and arguments to run instead of the login shell.
    pub shell: Option<Vec<String>>,
    /// Launchable profiles. A list in the file replaces the built-ins; it must
    /// not be empty. Default: [`default_profiles`].
    pub profiles: Vec<Profile>,
    /// Name of the profile a plain "new tab" uses; `None` selects the first.
    pub default_profile: Option<String>,
    /// Shell integration.
    pub shell_integration: ShellIntegrationSettings,
    /// Keyboard access to the menu bar.
    pub menus: MenuSettings,
    /// Window appearance.
    pub window: WindowSettings,
    /// Where "new terminal" opens. Default [`NewTerminal::Tab`].
    pub new_terminal: NewTerminal,
    /// Workspaces.
    pub workspaces: WorkspaceSettings,
    /// Status thresholds (`[status]`).
    pub status: StatusSettings,
    /// The activity panel (`[activity_panel]`).
    pub activity_panel: ActivityPanelSettings,
    /// The Overview (`[overview]`).
    pub overview: OverviewSettings,
    /// Which attention changes notify (`[notifications]`).
    pub notifications: NotificationSettings,
    /// The tray icon (`[tray]`).
    pub tray: TraySettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            font: FontSettings::default(),
            colors: ColorScheme::default(),
            tabs: TabSettings::default(),
            cursor: CursorSettings::default(),
            keyboard: KeyboardSettings::default(),
            scrollback_lines: 10_000,
            emoji_font: DEFAULT_EMOJI_FONT.to_owned(),
            keys: KeyOverrides::default(),
            shell: None,
            profiles: default_profiles(),
            default_profile: None,
            shell_integration: ShellIntegrationSettings::default(),
            menus: MenuSettings::default(),
            window: WindowSettings::default(),
            new_terminal: NewTerminal::default(),
            workspaces: WorkspaceSettings::default(),
            status: StatusSettings::default(),
            activity_panel: ActivityPanelSettings::default(),
            overview: OverviewSettings::default(),
            notifications: NotificationSettings::default(),
            tray: TraySettings::default(),
        }
    }
}

/// Largest `scrollback_lines`.
pub(crate) const MAX_SCROLLBACK: usize = 1_000_000;

/// The default `emoji_font`.
pub(crate) const DEFAULT_EMOJI_FONT: &str = "Noto Color Emoji";

impl Settings {
    /// Checks value ranges and that the key bindings resolve.
    fn validate(&self) -> Result<(), String> {
        self.font.validate()?;
        if self.scrollback_lines > MAX_SCROLLBACK {
            return Err(format!(
                "scrollback_lines {} exceeds the maximum of {MAX_SCROLLBACK}",
                self.scrollback_lines
            ));
        }
        if let Some(shell) = &self.shell
            && shell.first().is_none_or(String::is_empty)
        {
            return Err("shell must name a program".to_owned());
        }
        if !(MIN_OPACITY..=MAX_OPACITY).contains(&f64::from(self.window.opacity)) {
            return Err(format!(
                "window.opacity {} is out of range {MIN_OPACITY:?}..={MAX_OPACITY:?}",
                self.window.opacity
            ));
        }
        self.status.validate()?;
        self.activity_panel.validate()?;
        let bindings = keys::bindings(&self.keys).map_err(|e| e.to_string())?;
        profiles::validate(&self.profiles, &bindings, self.default_profile.as_deref())
    }

    /// Index into [`Settings::profiles`] of the default profile: the one named
    /// by `default_profile`, else the first.
    #[must_use]
    pub fn default_profile_index(&self) -> usize {
        self.default_profile
            .as_deref()
            .and_then(|name| self.profiles.iter().position(|p| p.name == name))
            .unwrap_or(0)
    }
}

/// Converts a byte offset into 1-based (line, column) with columns counted in chars.
pub(crate) fn line_col(src: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(src.len());
    let before = src.get(..offset).unwrap_or(src);
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

/// Parses and validates settings text; `path` is only used in errors.
pub(crate) fn parse(path: &Path, text: &str) -> Result<Settings, ConfigError> {
    let settings: Settings = toml::from_str(text).map_err(|e| {
        let (line, col) = e.span().map_or((1, 1), |s| line_col(text, s.start));
        ConfigError::Parse {
            path: path.to_owned(),
            line,
            col,
            message: e.message().to_owned(),
        }
    })?;
    settings
        .validate()
        .map_err(|message| ConfigError::Invalid {
            path: path.to_owned(),
            message,
        })?;
    Ok(settings)
}

/// Loads settings from `path`.
///
/// A missing file yields [`Settings::default`]. Parse and validation errors
/// carry the path (and line/column for syntax and schema errors).
///
/// # Errors
/// [`ConfigError::Io`] for read failures other than "not found",
/// [`ConfigError::Parse`] / [`ConfigError::Invalid`] for bad content.
pub fn load(path: &Path) -> Result<Settings, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(path, &text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(source) => Err(ConfigError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ProfileCwd;
    use crate::profiles::{MAX_PROFILE_ARGS, MAX_PROFILE_ENV, MAX_PROFILE_TEXT};

    fn write(dir: &tempfile::TempDir, text: &str) -> PathBuf {
        let p = dir.path().join("config.toml");
        std::fs::write(&p, text).unwrap();
        p
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let s = load(&dir.path().join("nope.toml")).unwrap();
        assert_eq!(s, Settings::default());
        assert_eq!(s.scrollback_lines, 10_000);
        assert_eq!(s.emoji_font, "Noto Color Emoji");
        assert_eq!(s.font.size_px, 14.0);
        assert_eq!(s.tabs.style, TabStyle::Wrap);
    }

    #[test]
    fn keyboard_settings_default_and_parse() {
        let dir = tempfile::tempdir().unwrap();
        let d = load(&dir.path().join("none.toml")).unwrap().keyboard;
        assert!(d.kitty_protocol && d.ime);
        let p = write(&dir, "[keyboard]\nkitty_protocol = false\nime = false\n");
        let k = load(&p).unwrap().keyboard;
        assert!(!k.kitty_protocol && !k.ime);
        let p = write(&dir, "[keyboard]\nbogus = true\n");
        assert!(load(&p).is_err());
    }

    #[test]
    fn tab_position_parses_and_rejects_left() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            load(&dir.path().join("none.toml")).unwrap().tabs.position,
            TabPosition::Top
        );
        let p = write(&dir, "[tabs]\nposition = \"bottom\"\n");
        assert_eq!(load(&p).unwrap().tabs.position, TabPosition::Bottom);
        let p = write(&dir, "[tabs]\nposition = \"left\"\n");
        assert!(load(&p).is_err());
    }

    #[test]
    fn opacity_range() {
        let dir = tempfile::tempdir().unwrap();
        assert!((load(&dir.path().join("none.toml")).unwrap().window.opacity - 1.0).abs() < 1e-6);
        for ok in ["0.1", "0.85", "1.0"] {
            let p = write(&dir, &format!("[window]\nopacity = {ok}\n"));
            assert!(load(&p).is_ok(), "{ok} should parse");
        }
        for bad in ["0.05", "1.5", "nan", "-1.0"] {
            let p = write(&dir, &format!("[window]\nopacity = {bad}\n"));
            assert!(load(&p).is_err(), "{bad} should be rejected");
        }
        let p = write(&dir, "[window]\nbogus = 1\n");
        assert!(load(&p).is_err());
    }

    #[test]
    fn cursor_style_parses() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            load(&dir.path().join("none.toml")).unwrap().cursor.style,
            CursorStyle::Block
        );
        for (text, want) in [
            ("block", CursorStyle::Block),
            ("beam", CursorStyle::Beam),
            ("underline", CursorStyle::Underline),
        ] {
            let p = write(&dir, &format!("[cursor]\nstyle = \"{text}\"\n"));
            assert_eq!(load(&p).unwrap().cursor.style, want);
            assert_eq!(want.as_str(), text);
        }
        let p = write(&dir, "[cursor]\nstyle = \"blink\"\n");
        assert!(load(&p).is_err(), "blinking is not offered");
    }

    #[test]
    fn partial_file_merges_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(
            &dir,
            "scrollback_lines = 500\n[font]\nsize_px = 18.0\n[tabs]\nstyle = \"scroll\"\n[colors]\nscheme = \"gruvbox-dark\"\n",
        );
        let s = load(&p).unwrap();
        assert_eq!(s.scrollback_lines, 500);
        assert_eq!(s.font.size_px, 18.0);
        assert_eq!(s.font.family, None);
        assert_eq!(s.tabs.style, TabStyle::Scroll);
        assert_eq!(s.colors.name(), "gruvbox-dark");
        assert_eq!(s.emoji_font, "Noto Color Emoji");
    }

    #[test]
    fn unknown_key_is_error_with_location() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "scrollback_lines = 5\n\nscrolback = 3\n");
        match load(&p).unwrap_err() {
            ConfigError::Parse {
                path, line, col, ..
            } => {
                assert_eq!(path, p);
                assert_eq!((line, col), (3, 1));
            }
            e => panic!("unexpected {e:?}"),
        }
    }

    #[test]
    fn bad_values_rejected() {
        let dir = tempfile::tempdir().unwrap();
        for text in [
            "[font]\nsize_px = 3.0\n",
            "[font]\nsize_px = 201.0\n",
            "scrollback_lines = 1000001\n",
            "[keys]\nnew_tab = \"ctrl+t\"\n",
            "[keys]\nbogus = \"ctrl+shift+t\"\n",
            "shell = []\n",
            "[cursor]\nstyle = \"blink\"\n",
            "[cursor]\nstyle = \"Block\"\n",
            "[cursor]\nstyle = 1\n",
            "[cursor]\nblinking = true\n",
            "new_terminal = \"pane\"\n",
            "[workspaces]\nwindow_mode = \"tabs\"\n",
            "[workspaces]\nauto = true\n",
        ] {
            let p = write(&dir, text);
            assert!(load(&p).is_err(), "should reject {text:?}");
        }
    }

    #[test]
    fn named_scheme_selects_its_colors() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[colors]\nscheme = \"gruvbox-dark\"\n");
        let s = load(&p).unwrap();
        assert_eq!(s.colors.background, Rgb(0x28, 0x28, 0x28));
        assert_eq!(s.colors, schemes::scheme("gruvbox-dark").unwrap());
    }

    #[test]
    fn scheme_name_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[colors]\nscheme = \"gruvbox-dark\"\n");
        assert_eq!(load(&p).unwrap().colors.name(), "gruvbox-dark");
        let p = write(&dir, "");
        assert_eq!(load(&p).unwrap().colors.name(), "crisp-dark");
    }

    #[test]
    fn each_removed_colour_key_names_itself() {
        let dir = tempfile::tempdir().unwrap();
        let pal = vec!["\"#000000\""; 16].join(", ");
        for (key, value) in [
            ("foreground", "\"#000000\"".to_string()),
            ("background", "\"#000000\"".to_string()),
            ("cursor", "\"#000000\"".to_string()),
            ("selection", "\"#000000\"".to_string()),
            ("palette", format!("[{pal}]")),
        ] {
            let p = write(
                &dir,
                &format!("[colors]\nscheme = \"gruvbox-dark\"\n{key} = {value}\n"),
            );
            let msg = load(&p).unwrap_err().to_string();
            let want =
                format!("colors.{key} was removed: colour overrides are gone; choose a `scheme`");
            assert!(msg.contains(&want), "{msg:?} lacks {want:?}");
        }
    }

    #[test]
    fn unknown_scheme_lists_the_names() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[colors]\nscheme = \"nope\"\n");
        let msg = load(&p).unwrap_err().to_string();
        for name in schemes::SCHEME_NAMES {
            assert!(msg.contains(name), "{msg:?} lacks {name}");
        }
    }

    #[test]
    fn default_is_crisp_dark() {
        let d = Settings::default().colors;
        assert_eq!(d, schemes::scheme("crisp-dark").unwrap());
        // The documented look, so a change to the default is noticed.
        assert_eq!(d.foreground, Rgb(0xda, 0xda, 0xda));
        assert_eq!(d.background, Rgb(0x1b, 0x1c, 0x1f));
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[colors]\nscheme = \"crisp-dark\"\n");
        assert_eq!(load(&p).unwrap().colors, ColorScheme::default());
    }

    #[test]
    fn unknown_key_in_colors_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(
            &dir,
            "[colors]\nscheme = \"gruvbox-dark\"\nforegrund = \"#000000\"\n",
        );
        assert!(matches!(load(&p), Err(ConfigError::Parse { .. })));
    }

    fn profile_names(s: &Settings) -> Vec<&str> {
        s.profiles.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn defaults_have_shell_and_claude_code_here() {
        let s = Settings::default();
        assert_eq!(profile_names(&s), ["Shell", "Claude Code here"]);
        assert_eq!(s.profiles[0].command, None);
        assert_eq!(s.profiles[0].cwd, ProfileCwd::Current);
        assert_eq!(s.profiles[1].command, Some(vec!["claude".to_owned()]));
        assert_eq!(s.profiles[1].agent.as_deref(), Some("claude-code"));
        assert_eq!(s.default_profile_index(), 0);
        assert!(s.shell_integration.enabled);
    }

    #[test]
    fn user_profiles_replace_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(
            &dir,
            "[[profiles]]\nname = \"Logs\"\ncommand = [\"tail\", \"-f\", \"/var/log/x\"]\ncwd = \"~/logs\"\nenv = { A = \"1\" }\nshortcut = \"ctrl+shift+l\"\n",
        );
        let s = load(&p).unwrap();
        assert_eq!(s.profiles.len(), 1);
        let l = &s.profiles[0];
        assert_eq!(l.name, "Logs");
        assert_eq!(l.command.as_deref().map(<[String]>::len), Some(3));
        assert_eq!(l.cwd, ProfileCwd::Fixed("~/logs".to_owned()));
        assert_eq!(l.env.get("A").map(String::as_str), Some("1"));
        assert_eq!(l.shortcut.as_deref(), Some("ctrl+shift+l"));
    }

    #[test]
    fn default_profile_selects_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "default_profile = \"Claude Code here\"\n");
        assert_eq!(load(&p).unwrap().default_profile_index(), 1);
    }

    #[test]
    fn profile_validation_rejects() {
        let dir = tempfile::tempdir().unwrap();
        let long = "x".repeat(65);
        for (text, needle) in [
            (
                "[[profiles]]\nname = \"A\"\n[[profiles]]\nname = \"A\"\n".to_owned(),
                "duplicate",
            ),
            ("[[profiles]]\nname = \"\"\n".to_owned(), "name"),
            (format!("[[profiles]]\nname = \"{long}\"\n"), "name"),
            ("[[profiles]]\nname = \"A\"\ncommand = []\n".to_owned(), "command"),
            ("[[profiles]]\nname = \"A\"\ncwd = \"relative/dir\"\n".to_owned(), "cwd"),
            ("[[profiles]]\nname = \"A\"\nenv = { \"A=B\" = \"1\" }\n".to_owned(), "env"),
            ("[[profiles]]\nname = \"A\"\nenv = { \"\" = \"1\" }\n".to_owned(), "env"),
            ("[[profiles]]\nname = \"A\"\nicon = \"abcde\"\n".to_owned(), "icon"),
            (
                "[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+l\"\n".to_owned(),
                "reserved",
            ),
            (
                "[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+t\"\n".to_owned(),
                "new_tab",
            ),
            (
                "[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+l\"\n[[profiles]]\nname = \"B\"\nshortcut = \"ctrl+shift+l\"\n".to_owned(),
                "same shortcut",
            ),
            ("default_profile = \"Nope\"\n".to_owned(), "default_profile"),
            ("[[profiles]]\nname = \"A\"\nagent = \"Bad Id!\"\n".to_owned(), "agent"),
            ("profiles = []\n".to_owned(), "at least one"),
            ("[[profiles]]\nname = \"A\"\nbogus = 1\n".to_owned(), "bogus"),
        ] {
            let p = write(&dir, &text);
            let err = load(&p).expect_err(&format!("should reject {text:?}")).to_string();
            assert!(err.contains(needle), "{text:?}: {err:?} should mention {needle:?}");
        }
    }

    /// A `[[profiles]]` entry named "A" with `body` after its name.
    fn profile_a(body: &str) -> String {
        format!("[[profiles]]\nname = \"A\"\n{body}")
    }

    /// TOML for a list of `n` copies of `item`.
    fn toml_list(item: &str, n: usize) -> String {
        format!("[{}]", vec![format!("\"{item}\""); n].join(", "))
    }

    /// TOML for an inline table of `n` env pairs `Kn = value`.
    fn toml_env(n: usize, value: &str) -> String {
        let pairs: Vec<String> = (0..n).map(|i| format!("K{i} = \"{value}\"")).collect();
        format!("{{ {} }}", pairs.join(", "))
    }

    #[test]
    fn profile_validation_enforces_the_launch_caps() {
        // A profile the server's handshake would refuse must never load: the
        // default profile rides on every window's Attach (R19).
        let dir = tempfile::tempdir().unwrap();
        let x = |n: usize| "x".repeat(n);
        let over = MAX_PROFILE_TEXT + 1;
        for (body, needle) in [
            (
                format!("command = {}\n", toml_list("a", MAX_PROFILE_ARGS + 1)),
                "arguments",
            ),
            (format!("command = [\"{}\"]\n", x(over)), "argument"),
            (format!("cwd = \"/{}\"\n", x(MAX_PROFILE_TEXT)), "cwd"),
            (
                format!("env = {}\n", toml_env(MAX_PROFILE_ENV + 1, "1")),
                "env",
            ),
            (format!("env = {{ {} = \"1\" }}\n", x(over)), "env"),
            (format!("env = {}\n", toml_env(1, &x(over))), "env"),
            ("command = [\"a\\u0000b\"]\n".to_owned(), "NUL"),
            ("cwd = \"/a\\u0000b\"\n".to_owned(), "NUL"),
            ("env = { \"A\\u0000\" = \"1\" }\n".to_owned(), "NUL"),
            ("env = { A = \"1\\u0000\" }\n".to_owned(), "NUL"),
            ("icon = \"\\u0000\"\n".to_owned(), "NUL"),
        ] {
            let text = profile_a(&body);
            let p = write(&dir, &text);
            let err = load(&p)
                .expect_err(&format!("should reject {body:.80?}"))
                .to_string();
            assert!(
                err.contains("profile \"A\""),
                "{body:.80?}: {err:.200?} names the profile"
            );
            assert!(
                err.contains(needle),
                "{body:.80?}: {err:.200?} should mention {needle:?}"
            );
        }
        let p = write(&dir, "[[profiles]]\nname = \"A\\u0000\"\n");
        let err = load(&p).expect_err("NUL in a name").to_string();
        assert!(err.contains("NUL"), "{err}");

        // At the limits it loads.
        let at = profile_a(&format!(
            "command = {}\nenv = {}\ncwd = \"/{}\"\n",
            toml_list(&x(MAX_PROFILE_TEXT), MAX_PROFILE_ARGS),
            toml_env(MAX_PROFILE_ENV, &x(MAX_PROFILE_TEXT)),
            x(MAX_PROFILE_TEXT - 1),
        ));
        load(&write(&dir, &at)).expect("a profile at every limit loads");
    }

    #[test]
    fn profile_bindings_resolve_chords_to_indexes() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(
            &dir,
            "[[profiles]]\nname = \"A\"\n[[profiles]]\nname = \"B\"\nshortcut = \"ctrl+shift+l\"\n",
        );
        let s = load(&p).unwrap();
        assert_eq!(
            crate::profile_bindings(&s.profiles).unwrap(),
            vec![(crate::parse_chord("ctrl+shift+l").unwrap(), 1)]
        );
    }

    #[test]
    fn shortcut_clash_follows_overridden_actions() {
        let dir = tempfile::tempdir().unwrap();
        let ok = write(
            &dir,
            "[keys]\nnew_tab = \"ctrl+shift+k\"\n[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+t\"\n",
        );
        assert!(load(&ok).is_ok());
        let bad = write(
            &dir,
            "[keys]\nnew_tab = \"ctrl+shift+k\"\n[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+k\"\n",
        );
        let err = load(&bad).unwrap_err().to_string();
        assert!(err.contains("new_tab"), "{err}");
    }

    #[test]
    fn shell_integration_can_be_turned_off() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[shell_integration]\nenabled = false\n");
        assert!(!load(&p).unwrap().shell_integration.enabled);
    }

    #[test]
    fn menus_settings_default_and_parse() {
        let d = Settings::default();
        assert!(d.menus.alt_tap);
        assert!(!d.menus.alt_letters);
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[menus]\nalt_letters = true\n");
        let s = load(&p).unwrap();
        assert!(s.menus.alt_letters);
        assert!(s.menus.alt_tap, "an unset key keeps its default");
        let p = write(&dir, "[menus]\nalt_tap = false\n");
        assert!(!load(&p).unwrap().menus.alt_tap);
        let p = write(&dir, "[menus]\nalt_tapp = false\n");
        assert!(load(&p).is_err(), "an unknown key is rejected");
    }

    #[test]
    fn font_fallbacks_parse_and_validate() {
        assert_eq!(Settings::default().font.fallbacks, Vec::<String>::new());
        let dir = tempfile::tempdir().unwrap();
        let p = write(
            &dir,
            "[font]\nfallbacks = [\"Noto Sans Mono CJK SC\", \"Symbols Nerd Font\"]\n",
        );
        let s = load(&p).unwrap();
        assert_eq!(
            s.font.fallbacks,
            vec!["Noto Sans Mono CJK SC", "Symbols Nerd Font"]
        );
        // The limits themselves are accepted.
        let names =
            vec![format!("\"{}\"", "a".repeat(MAX_FONT_FALLBACK_BYTES)); MAX_FONT_FALLBACKS];
        let p = write(
            &dir,
            &format!("[font]\nfallbacks = [{}]\n", names.join(", ")),
        );
        assert_eq!(load(&p).unwrap().font.fallbacks.len(), MAX_FONT_FALLBACKS);
    }

    #[test]
    fn ligatures_default_off_and_parse() {
        assert!(!Settings::default().font.ligatures);
        assert!(!FontSettings::default().ligatures);
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[font]\nligatures = true\n");
        let s = load(&p).unwrap();
        assert!(s.font.ligatures);
        assert_eq!(s.font.size_px, 14.0, "the other keys keep their defaults");
        let p = write(&dir, "[font]\nfamily = \"JetBrains Mono\"\n");
        assert!(!load(&p).unwrap().font.ligatures, "unset stays off");
        let p = write(&dir, "[font]\nligatures = \"yes\"\n");
        assert!(load(&p).is_err(), "not a bool");
        let p = write(&dir, "[font]\nligature = true\n");
        assert!(load(&p).is_err(), "an unknown key is rejected");
    }

    #[test]
    fn too_many_fallbacks_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let seventeen = vec!["\"DejaVu Sans Mono\""; 17].join(", ");
        for (text, needle) in [
            (format!("[font]\nfallbacks = [{seventeen}]\n"), "at most 16"),
            ("[font]\nfallbacks = [\"\"]\n".to_owned(), "empty"),
            (
                "[font]\nfallbacks = [\"Mono\\u0000Bold\"]\n".to_owned(),
                "NUL",
            ),
            (
                format!("[font]\nfallbacks = [\"{}\"]\n", "a".repeat(129)),
                "128 bytes",
            ),
        ] {
            let p = write(&dir, &text);
            match load(&p) {
                Err(ConfigError::Invalid { message, .. }) => {
                    assert!(message.contains(needle), "{message:?} lacks {needle:?}");
                }
                other => panic!("should reject {text:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn workspace_settings_default_to_window_mode_tabs_and_no_auto() {
        let s = Settings::default();
        assert_eq!(s.new_terminal, NewTerminal::Tab);
        assert_eq!(s.workspaces.window_mode, WindowMode::Window);
        assert!(!s.workspaces.auto_per_repo);
    }

    #[test]
    fn workspace_settings_parse() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(
            &dir,
            "new_terminal = \"window\"\n[workspaces]\nwindow_mode = \"switcher\"\nauto_per_repo = true\n",
        );
        let s = load(&p).unwrap();
        assert_eq!(s.new_terminal, NewTerminal::Window);
        assert_eq!(s.workspaces.window_mode, WindowMode::Switcher);
        assert!(s.workspaces.auto_per_repo);
        assert_eq!(NewTerminal::Window.as_str(), "window");
        assert_eq!(WindowMode::Switcher.as_str(), "switcher");
    }

    #[test]
    fn window_mode_single_parses() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[workspaces]\nwindow_mode = \"single\"\n");
        let s = load(&p).unwrap();
        assert_eq!(s.workspaces.window_mode, WindowMode::Single);
        assert_eq!(WindowMode::Single.as_str(), "single");
        // Single acts as Switcher (spec §7); Window does not switch.
        assert!(WindowMode::Single.switches());
        assert!(WindowMode::Switcher.switches());
        assert!(!WindowMode::Window.switches());
    }

    #[test]
    fn status_settings_validate_ranges() {
        let dir = tempfile::tempdir().unwrap();
        let s = Settings::default();
        assert_eq!(s.status.long_running_secs, 10);
        assert_eq!(s.status.quiet_after_secs, 30);
        assert_eq!(s.status.busy_min_secs, 2);
        let p = write(
            &dir,
            "[status]\nlong_running_secs = 1\nquiet_after_secs = 86400\n",
        );
        let s = load(&p).unwrap();
        assert_eq!(s.status.long_running_secs, 1);
        assert_eq!(s.status.quiet_after_secs, 86_400);
        assert_eq!(s.status.busy_min_secs, 2);
        for key in ["long_running_secs", "quiet_after_secs", "busy_min_secs"] {
            for bad in [0, 86_401] {
                let p = write(&dir, &format!("[status]\n{key} = {bad}\n"));
                match load(&p).unwrap_err() {
                    ConfigError::Invalid { message, .. } => {
                        assert!(message.contains(key), "{message}");
                    }
                    e => panic!("{key} = {bad}: unexpected {e:?}"),
                }
            }
        }
        let p = write(&dir, "[status]\nbogus = 1\n");
        assert!(matches!(load(&p), Err(ConfigError::Parse { .. })));
    }

    #[test]
    fn activity_panel_settings_validate() {
        let dir = tempfile::tempdir().unwrap();
        let d = Settings::default().activity_panel;
        assert_eq!(d.side, PanelSide::Right);
        assert_eq!(d.width_px, 360.0);
        assert!(d.open_for_agents);
        let p = write(
            &dir,
            "[activity_panel]\nside = \"left\"\nwidth_px = 160.0\nopen_for_agents = false\n",
        );
        let s = load(&p).unwrap().activity_panel;
        assert_eq!(s.side, PanelSide::Left);
        assert_eq!(s.width_px, 160.0);
        assert!(!s.open_for_agents);
        let p = write(&dir, "[activity_panel]\nwidth_px = 1200.0\n");
        let s = load(&p).unwrap().activity_panel;
        assert_eq!((s.side, s.width_px), (PanelSide::Right, 1200.0));
        for bad in ["159.9", "1200.5", "nan", "inf", "-360.0"] {
            let p = write(&dir, &format!("[activity_panel]\nwidth_px = {bad}\n"));
            match load(&p).unwrap_err() {
                ConfigError::Invalid { message, .. } => {
                    assert!(message.contains("activity_panel.width_px"), "{message}");
                }
                e => panic!("width_px = {bad}: unexpected {e:?}"),
            }
        }
        for text in [
            "[activity_panel]\nside = \"top\"\n",
            "[activity_panel]\nbogus = 1\n",
        ] {
            let p = write(&dir, text);
            assert!(
                matches!(load(&p), Err(ConfigError::Parse { .. })),
                "should reject {text:?}"
            );
        }
    }

    #[test]
    fn overview_rows_defaults_to_auto() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::default().overview.rows, RowLayout::Auto);
        let p = write(&dir, "scrollback_lines = 500\n");
        assert_eq!(load(&p).unwrap().overview.rows, RowLayout::Auto);
    }

    #[test]
    fn overview_rows_parses_each_value() {
        let dir = tempfile::tempdir().unwrap();
        for (text, want) in [
            ("auto", RowLayout::Auto),
            ("one-line", RowLayout::OneLine),
            ("two-line", RowLayout::TwoLine),
        ] {
            let p = write(&dir, &format!("[overview]\nrows = \"{text}\"\n"));
            assert_eq!(load(&p).unwrap().overview.rows, want, "{text}");
        }
    }

    #[test]
    fn overview_rows_rejects_others() {
        let dir = tempfile::tempdir().unwrap();
        for text in [
            "[overview]\nrows = \"compact\"\n",
            "[overview]\nrow = \"auto\"\n",
        ] {
            let p = write(&dir, text);
            // The error points at line 2, inside the [overview] table.
            match load(&p).unwrap_err() {
                ConfigError::Parse { line, message, .. } => {
                    assert_eq!(line, 2, "{text:?}: {message}");
                }
                e => panic!("{text:?}: unexpected {e:?}"),
            }
        }
    }

    #[test]
    fn rgb_roundtrip() {
        assert_eq!(Rgb::parse("#0aFF10").unwrap(), Rgb(10, 255, 16));
        assert_eq!(Rgb(10, 255, 16).to_string(), "#0aff10");
    }

    #[test]
    fn notification_defaults() {
        let d = Settings::default();
        let n = &d.notifications;
        assert!(n.enabled);
        assert_eq!(n.when, crate::NotifyWhen::Unfocused);
        assert!(n.needs_you && n.failed && n.done && n.program);
        assert!(!n.gone_quiet && !n.working && !n.new_output);
        assert!(d.tray.enabled);
    }

    #[test]
    fn notifications_parse_and_reject_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(
            &dir,
            "[notifications]\nwhen = \"always\"\nprogram = false\ngone_quiet = true\n[tray]\nenabled = false\n",
        );
        let s = load(&p).unwrap();
        assert_eq!(s.notifications.when, crate::NotifyWhen::Always);
        assert!(!s.notifications.program);
        assert!(s.notifications.gone_quiet);
        assert!(s.notifications.done, "unset keys keep their defaults");
        assert!(!s.tray.enabled);
        let p = write(&dir, "[notifications]\nseen = true\n");
        let err = load(&p).unwrap_err().to_string();
        assert!(err.contains("seen"), "{err}");
        let p = write(&dir, "[notifications]\nwhen = \"never\"\n");
        assert!(load(&p).is_err());
        let p = write(&dir, "[tray]\nbogus = 1\n");
        assert!(load(&p).is_err());
    }
}
