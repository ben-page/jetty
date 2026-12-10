//! Settings types, defaults, loading and validation.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use toml::Spanned;
use toml::de::{DeTable, DeValue, ValueDeserializer};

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
    /// The file is not valid TOML (`key` is `None`), or a value does not match
    /// the settings schema.
    #[error("{}:{line}:{col}: {message}", path.display())]
    Parse {
        /// File that failed.
        path: PathBuf,
        /// 1-based line.
        line: usize,
        /// 1-based column, in characters.
        col: usize,
        /// The top-level key the error cost; `None` when the file is not TOML.
        key: Option<String>,
        /// Description of the problem.
        message: String,
    },
    /// A value parsed but is out of range or inconsistent.
    #[error("{}:{line}:{col}: {message}", path.display())]
    Invalid {
        /// File that failed.
        path: PathBuf,
        /// 1-based line of the offending key or value.
        line: usize,
        /// 1-based column, in characters.
        col: usize,
        /// The top-level key the error cost.
        key: Option<String>,
        /// Description of the problem.
        message: String,
    },
    /// An edit the writer was asked to make cannot be applied to the file.
    #[error("{}: {message}", path.display())]
    Edit {
        /// File the edit was for.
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

impl ConfigError {
    /// The top-level key the error is about; for a known key, that key kept
    /// its earlier value (its default at start). `None` for an error that is
    /// not about one key: a file that cannot be read or is not TOML, a watch
    /// or a writer error.
    #[must_use]
    pub fn key(&self) -> Option<&str> {
        match self {
            Self::Parse { key, .. } | Self::Invalid { key, .. } => key.as_deref(),
            _ => None,
        }
    }
}

/// What a load gives: the settings to run on and every error in the file.
#[derive(Debug)]
#[non_exhaustive]
pub struct Loaded {
    /// The settings: each key from the file, or its earlier value when it
    /// failed. They always pass every whole-file rule.
    pub settings: Settings,
    /// Every error, in file order.
    pub errors: Vec<ConfigError>,
}

impl Loaded {
    /// A load's result.
    #[must_use]
    pub fn new(settings: Settings, errors: Vec<ConfigError>) -> Self {
        Self { settings, errors }
    }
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

/// The rules a table's values keep by themselves. Every table has its own
/// check: the loader runs it on the table alone, and [`Settings::problems`]
/// runs every key's check and then the cross-key rules.
pub(crate) trait Check {
    /// Every rule the value breaks, each placed below its top-level key. The
    /// default, for a table whose types are its only rules: none.
    fn problems(&self) -> Vec<Problem> {
        Vec::new()
    }
}

/// Why a font family name breaks the limits of one [`FontSettings::fallbacks`]
/// entry (1 to [`MAX_FONT_FALLBACK_BYTES`] bytes, no NUL); `what` names it.
fn font_name_problem(what: &str, name: &str) -> Option<String> {
    if name.is_empty() {
        Some(format!("{what} is empty"))
    } else if name.len() > MAX_FONT_FALLBACK_BYTES {
        Some(format!(
            "{what} is longer than {MAX_FONT_FALLBACK_BYTES} bytes"
        ))
    } else if name.contains('\0') {
        Some(format!("{what} contains a NUL"))
    } else {
        None
    }
}

/// Font selection.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct FontSettings {
    /// Font family, at most [`MAX_FONT_FALLBACK_BYTES`] bytes with no NUL;
    /// `None` (or empty) asks for "Noto Sans Mono". When that is not
    /// installed, an installed monospaced font nearest regular weight is used
    /// (a proportional font only if no monospaced font is installed).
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

impl Check for FontSettings {
    /// The size range, the family name's limits, and the fallback list's.
    fn problems(&self) -> Vec<Problem> {
        let mut out = Vec::new();
        if !(MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(&f64::from(self.size_px)) {
            out.push(
                Problem::new(format!(
                    "font.size_px {} is out of range {MIN_FONT_SIZE:?}..={MAX_FONT_SIZE:?}",
                    self.size_px
                ))
                .at("size_px"),
            );
        }
        // An empty family is the system monospace font, as `None` is.
        if let Some(family) = self.family.as_deref().filter(|f| !f.is_empty())
            && let Some(why) = font_name_problem("font.family", family)
        {
            out.push(Problem::new(why).at("family"));
        }
        if self.fallbacks.len() > MAX_FONT_FALLBACKS {
            out.push(
                Problem::new(format!(
                    "font.fallbacks has {} entries; at most {MAX_FONT_FALLBACKS} are allowed",
                    self.fallbacks.len()
                ))
                .at("fallbacks"),
            );
        }
        for (i, name) in self.fallbacks.iter().enumerate() {
            if let Some(why) = font_name_problem(&format!("font.fallbacks[{i}]"), name) {
                out.push(Problem::new(why).at("fallbacks").at(i));
            }
        }
        out
    }
}

/// A choice value's spelling in the file: what serde writes for it (its
/// `rename_all`), the one place a choice enum's file values are spelled.
pub(crate) fn spelling<T: Serialize>(value: T) -> String {
    // A unit enum always serializes to a string, so the fallback never runs;
    // `choices_match_the_loader` reads every choice back to prove it.
    toml::Value::try_from(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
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

impl Check for TabSettings {}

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

impl Check for KeyboardSettings {}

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

/// Cursor settings.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct CursorSettings {
    /// The shape drawn until the program sets one (a program's own choice,
    /// such as vim's beam in insert mode, wins).
    pub style: CursorStyle,
}

impl Check for CursorSettings {}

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

impl Check for WindowSettings {
    /// An opacity outside [`MIN_OPACITY`]..=[`MAX_OPACITY`] (which also rules out NaN).
    fn problems(&self) -> Vec<Problem> {
        if (MIN_OPACITY..=MAX_OPACITY).contains(&f64::from(self.opacity)) {
            return Vec::new();
        }
        vec![
            Problem::new(format!(
                "window.opacity {} is out of range {MIN_OPACITY:?}..={MAX_OPACITY:?}",
                self.opacity
            ))
            .at("opacity"),
        ]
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

impl Check for MenuSettings {}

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

impl Check for ShellIntegrationSettings {}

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

impl Check for WorkspaceSettings {}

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

impl Check for StatusSettings {
    /// Each threshold outside 1..=[`MAX_STATUS_SECS`].
    fn problems(&self) -> Vec<Problem> {
        [
            ("long_running_secs", self.long_running_secs),
            ("quiet_after_secs", self.quiet_after_secs),
            ("busy_min_secs", self.busy_min_secs),
        ]
        .into_iter()
        .filter(|(_, v)| !(1..=MAX_STATUS_SECS).contains(v))
        .map(|(key, v)| {
            Problem::new(format!(
                "status.{key} {v} is out of range 1..={MAX_STATUS_SECS}"
            ))
            .at(key)
        })
        .collect()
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

impl Check for ActivityPanelSettings {
    /// A width outside [`ACTIVITY_PANEL_WIDTH_MIN`]..=[`ACTIVITY_PANEL_WIDTH_MAX`] (which also rules out NaN).
    fn problems(&self) -> Vec<Problem> {
        if (ACTIVITY_PANEL_WIDTH_MIN..=ACTIVITY_PANEL_WIDTH_MAX).contains(&self.width_px) {
            return Vec::new();
        }
        vec![
            Problem::new(format!(
                "activity_panel.width_px {} is out of range \
                 {ACTIVITY_PANEL_WIDTH_MIN:?}..={ACTIVITY_PANEL_WIDTH_MAX:?}",
                self.width_px
            ))
            .at("width_px"),
        ]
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

impl Check for OverviewSettings {}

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

impl Check for ColorScheme {}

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

impl Check for KeyOverrides {
    /// Every reason `[keys]` does not resolve, each placed at the override it
    /// is about.
    fn problems(&self) -> Vec<Problem> {
        keys::binding_problems(self)
            .into_iter()
            .map(|p| Problem::new(p.message).at(p.action.as_str()))
            .collect()
    }
}

impl Check for NotificationSettings {}

impl Check for TraySettings {}

/// All user settings. Every field is optional in the file; missing ones take
/// their defaults, and unknown keys are errors. [`load`] reads each top-level
/// key by itself.
#[derive(Clone, Debug, PartialEq)]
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
    /// Emoji font family, 1 to [`MAX_FONT_FALLBACK_BYTES`] bytes with no NUL.
    /// Default `Noto Color Emoji`.
    pub emoji_font: String,
    /// Key binding overrides.
    pub keys: KeyOverrides,
    /// Program and arguments to run instead of the login shell, within a
    /// profile command's caps: at most [`crate::MAX_PROFILE_ARGS`] entries,
    /// each at most [`crate::MAX_PROFILE_TEXT`] bytes with no NUL.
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
    /// The strict check: the first rule any key breaks, or a whole-file rule.
    /// The loader's result always passes it.
    fn validate(&self) -> Result<(), String> {
        match self.problems().into_iter().next() {
            Some((_, p)) => Err(p.message),
            None => Ok(()),
        }
    }

    /// Every rule each key's value breaks, with its top-level key (each key's
    /// own check, in field order), then the first whole-file rule broken.
    fn problems(&self) -> Vec<(&'static str, Problem)> {
        let mut out = Vec::new();
        let mut add = |key, ps: Vec<Problem>| out.extend(ps.into_iter().map(|p| (key, p)));
        add("font", self.font.problems());
        add("colors", self.colors.problems());
        add("tabs", self.tabs.problems());
        add("cursor", self.cursor.problems());
        add("keyboard", self.keyboard.problems());
        add(
            "scrollback_lines",
            scrollback_problems(&self.scrollback_lines),
        );
        add("emoji_font", emoji_font_problems(&self.emoji_font));
        add("keys", self.keys.problems());
        add("shell", shell_problems(&self.shell));
        add("profiles", profiles::problems(&self.profiles));
        add("default_profile", no_rules(&self.default_profile));
        add("shell_integration", self.shell_integration.problems());
        add("menus", self.menus.problems());
        add("window", self.window.problems());
        add("new_terminal", no_rules(&self.new_terminal));
        add("workspaces", self.workspaces.problems());
        add("status", self.status.problems());
        add("activity_panel", self.activity_panel.problems());
        add("overview", self.overview.problems());
        add("notifications", self.notifications.problems());
        add("tray", self.tray.problems());
        if let Some((pair, p)) = Pair::ALL.iter().find_map(|r| r.check(self).map(|p| (r, p))) {
            out.push((pair.keys().1.name(), p));
        }
        out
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

// ---- Loading: one bad key costs only itself ----
//
// The file is parsed as TOML once; then each top-level key is read by itself.
// A key that does not deserialize, or breaks a rule of its own, keeps the
// caller's base value and reports every rule it breaks (serde stops at its
// first error, so a key that does not deserialize reports one). Then the
// whole-file rules tie keys in pairs; a pair that does not fit falls back
// until it does, in the end to the defaults.

/// Converts a byte offset into 1-based (line, column) with columns counted in chars.
pub(crate) fn line_col(src: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(src.len());
    let before = src.get(..offset).unwrap_or(src);
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

/// One step of a path below a top-level key's value.
#[derive(Clone, Debug)]
pub(crate) enum Seg {
    /// A key of a table.
    Key(String),
    /// An entry of a list.
    Index(usize),
}

impl From<&str> for Seg {
    fn from(key: &str) -> Self {
        Self::Key(key.to_owned())
    }
}

impl From<usize> for Seg {
    fn from(i: usize) -> Self {
        Self::Index(i)
    }
}

/// A rule a value breaks: where, below its top-level key, and why.
#[derive(Debug)]
pub(crate) struct Problem {
    /// The path from the top-level key's value to the offending value; empty
    /// for the value itself.
    at: Vec<Seg>,
    /// What is wrong, in words the user reads.
    pub(crate) message: String,
}

impl Problem {
    /// A problem with the top-level key's value itself.
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            at: Vec::new(),
            message: message.into(),
        }
    }

    /// The same problem one step further down.
    #[must_use]
    pub(crate) fn at(mut self, seg: impl Into<Seg>) -> Self {
        self.at.push(seg.into());
        self
    }

    /// The same problem with `what: ` before its message.
    #[must_use]
    pub(crate) fn about(mut self, what: &str) -> Self {
        self.message = format!("{what}: {}", self.message);
        self
    }

    /// The same problem one step further up: below `seg`.
    #[must_use]
    pub(crate) fn under(mut self, seg: impl Into<Seg>) -> Self {
        self.at.insert(0, seg.into());
        self
    }
}

/// `scrollback_lines` over [`MAX_SCROLLBACK`].
#[allow(clippy::trivially_copy_pass_by_ref)] // one shape for every key's rules
fn scrollback_problems(lines: &usize) -> Vec<Problem> {
    if *lines <= MAX_SCROLLBACK {
        return Vec::new();
    }
    vec![Problem::new(format!(
        "scrollback_lines {lines} exceeds the maximum of {MAX_SCROLLBACK}"
    ))]
}

/// An `emoji_font` outside one [`FontSettings::fallbacks`] entry's limits.
#[allow(clippy::ptr_arg)] // one shape for every key's rules
fn emoji_font_problems(name: &String) -> Vec<Problem> {
    font_name_problem("emoji_font", name)
        .map(Problem::new)
        .into_iter()
        .collect()
}

/// A `shell` that names no program, or breaks a profile command's caps.
#[allow(clippy::ref_option)] // one shape for every key's rules
fn shell_problems(shell: &Option<Vec<String>>) -> Vec<Problem> {
    let Some(argv) = shell else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if argv.first().is_none_or(String::is_empty) {
        out.push(Problem::new("shell must name a program"));
    }
    out.extend(profiles::command_cap_problems("shell", argv));
    out
}

/// The keys a whole-file rule ties together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tied {
    Keys,
    Profiles,
    DefaultProfile,
}

impl Tied {
    const ALL: [Self; 3] = [Self::Keys, Self::Profiles, Self::DefaultProfile];

    fn name(self) -> &'static str {
        match self {
            Self::Keys => "keys",
            Self::Profiles => "profiles",
            Self::DefaultProfile => "default_profile",
        }
    }
}

/// A whole-file rule: the second key must fit the first.
#[derive(Clone, Copy, Debug)]
enum Pair {
    /// No profile shortcut takes an action's chord.
    Shortcuts,
    /// `default_profile` names a profile.
    DefaultProfile,
}

impl Pair {
    const ALL: [Self; 2] = [Self::Shortcuts, Self::DefaultProfile];

    /// (the key fitted to, the key that must fit it).
    fn keys(self) -> (Tied, Tied) {
        match self {
            Self::Shortcuts => (Tied::Keys, Tied::Profiles),
            Self::DefaultProfile => (Tied::Profiles, Tied::DefaultProfile),
        }
    }

    /// The problem with the second key when it does not fit the first. The
    /// second key's default always fits.
    fn check(self, s: &Settings) -> Option<Problem> {
        match self {
            Self::Shortcuts => {
                let bindings = keys::bindings(&s.keys).unwrap_or_else(|_| keys::default_bindings());
                profiles::clash(&s.profiles, &bindings)
            }
            Self::DefaultProfile => s
                .default_profile
                .as_deref()
                .filter(|name| !s.profiles.iter().any(|p| p.name == *name))
                .map(|name| Problem::new(format!("default_profile {name:?} names no profile"))),
        }
    }
}

/// Where a key's value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// The key is not in the file.
    Default,
    /// The file's value loaded.
    File,
    /// The file's value failed: the base value (or, if that breaks a rule of
    /// its own, the default).
    Kept,
}

/// A top-level key as the file has it.
struct Entry<'a> {
    name: &'static str,
    key_span: Range<usize>,
    value: Spanned<DeValue<'a>>,
}

impl Entry<'_> {
    /// The byte offset of `at` below this key: the deepest step the file
    /// has, else the key itself. A table's own place is its key.
    fn offset(&self, at: &[Seg]) -> usize {
        let mut cur = &self.value;
        let mut found = (at.is_empty() && !cur.get_ref().is_table()).then(|| cur.span());
        for seg in at {
            let next = match seg {
                Seg::Key(k) => cur.get_ref().get(k.as_str()),
                Seg::Index(i) => cur.get_ref().get(*i),
            };
            let Some(next) = next else { break };
            cur = next;
            found = Some(cur.span());
        }
        found.unwrap_or_else(|| self.key_span.clone()).start
    }
}

/// One load in progress.
struct Loader<'a> {
    path: &'a Path,
    text: &'a str,
    base: &'a Settings,
    defaults: &'a Settings,
    out: Settings,
    /// Each error with its byte offset, for file order.
    errors: Vec<(usize, ConfigError)>,
    /// Where each tied key's value came from, by [`Tied`].
    sources: [Source; 3],
    /// The file's entry for each tied key, by [`Tied`].
    tied: [Option<Entry<'a>>; 3],
}

/// The value of a key that failed: `base`, unless that breaks a rule of its
/// own, then `default`.
fn kept<T: Clone>(base: &T, default: &T, rules: impl Fn(&T) -> Vec<Problem>) -> (T, Source) {
    let pick = if rules(base).is_empty() {
        base
    } else {
        default
    };
    (pick.clone(), Source::Kept)
}

/// One fall-back step for `slot`: from the file's value to the kept one
/// (`from_file`), else to the default.
fn step<T: Clone>(
    slot: &mut T,
    base: &T,
    default: &T,
    from_file: bool,
    rules: impl Fn(&T) -> Vec<Problem>,
) -> Source {
    if from_file {
        let (v, source) = kept(base, default, rules);
        *slot = v;
        source
    } else {
        slot.clone_from(default);
        Source::Default
    }
}

/// The check of a top-level value whose type is its only rule (`new_terminal`;
/// `default_profile`, whose one rule ties it to `profiles`).
fn no_rules<T>(_: &T) -> Vec<Problem> {
    Vec::new()
}

impl<'a> Loader<'a> {
    fn new(path: &'a Path, text: &'a str, base: &'a Settings, defaults: &'a Settings) -> Self {
        Self {
            path,
            text,
            base,
            defaults,
            out: defaults.clone(),
            errors: Vec::new(),
            sources: [Source::Default; 3],
            tied: [None, None, None],
        }
    }

    /// Records an error at byte `offset`.
    fn error(&mut self, offset: usize, make: impl FnOnce(usize, usize) -> ConfigError) {
        let (line, col) = line_col(self.text, offset);
        self.errors.push((offset, make(line, col)));
    }

    /// Records a rule `entry`'s value breaks.
    fn invalid(&mut self, entry: &Entry<'_>, p: Problem) {
        let path = self.path.to_owned();
        let key = Some(entry.name.to_owned());
        self.error(entry.offset(&p.at), |line, col| ConfigError::Invalid {
            path,
            line,
            col,
            key,
            message: p.message,
        });
    }

    /// Reads one top-level key into the result.
    fn key(&mut self, name: &str, key_span: Range<usize>, value: Spanned<DeValue<'a>>) {
        let (b, d) = (self.base, self.defaults);
        macro_rules! take {
            ($field:ident) => {
                take!($field, Check::problems)
            };
            ($field:ident, $rules:expr) => {{
                let e = Entry {
                    name: stringify!($field),
                    key_span,
                    value,
                };
                self.out.$field = self.take(&e, &b.$field, &d.$field, $rules).0;
            }};
        }
        macro_rules! tie {
            ($field:ident, $tied:expr, $rules:expr) => {{
                let e = Entry {
                    name: stringify!($field),
                    key_span,
                    value,
                };
                let (v, source) = self.take(&e, &b.$field, &d.$field, $rules);
                self.out.$field = v;
                self.sources[$tied as usize] = source;
                self.tied[$tied as usize] = Some(e);
            }};
        }
        match name {
            "font" => take!(font),
            "colors" => take!(colors),
            "tabs" => take!(tabs),
            "cursor" => take!(cursor),
            "keyboard" => take!(keyboard),
            "scrollback_lines" => take!(scrollback_lines, scrollback_problems),
            "emoji_font" => take!(emoji_font, emoji_font_problems),
            "keys" => tie!(keys, Tied::Keys, Check::problems),
            "shell" => take!(shell, shell_problems),
            "profiles" => tie!(profiles, Tied::Profiles, |p: &Vec<Profile>| {
                profiles::problems(p)
            }),
            "default_profile" => tie!(default_profile, Tied::DefaultProfile, no_rules),
            "shell_integration" => take!(shell_integration),
            "menus" => take!(menus),
            "window" => take!(window),
            "new_terminal" => take!(new_terminal, no_rules),
            "workspaces" => take!(workspaces),
            "status" => take!(status),
            "activity_panel" => take!(activity_panel),
            "overview" => take!(overview),
            "notifications" => take!(notifications),
            "tray" => take!(tray),
            unknown => {
                let path = self.path.to_owned();
                let key = Some(unknown.to_owned());
                let message = format!("unknown setting `{unknown}`; it is ignored");
                self.error(key_span.start, |line, col| ConfigError::Parse {
                    path,
                    line,
                    col,
                    key,
                    message,
                });
            }
        }
    }

    /// The file's value for `entry`, or the kept value when it does not
    /// deserialize or breaks a rule (each rule broken is an error).
    fn take<T: DeserializeOwned + Clone>(
        &mut self,
        entry: &Entry<'a>,
        base: &T,
        default: &T,
        rules: impl Fn(&T) -> Vec<Problem>,
    ) -> (T, Source) {
        match T::deserialize(ValueDeserializer::from(entry.value.clone())) {
            Ok(v) => {
                let problems = rules(&v);
                if problems.is_empty() {
                    return (v, Source::File);
                }
                for p in problems {
                    self.invalid(entry, p);
                }
            }
            Err(e) => {
                let offset = e.span().map_or(entry.key_span.start, |s| s.start);
                let path = self.path.to_owned();
                let key = Some(entry.name.to_owned());
                let message = e.message().to_owned();
                self.error(offset, |line, col| ConfigError::Parse {
                    path,
                    line,
                    col,
                    key,
                    message,
                });
            }
        }
        kept(base, default, rules)
    }

    /// Falls back `key`: from the file's value to its kept value, else to
    /// its default.
    fn fall_back(&mut self, key: Tied) {
        let (b, d) = (self.base, self.defaults);
        let i = key as usize;
        let from_file = self.sources[i] == Source::File;
        self.sources[i] = match key {
            Tied::Keys => step(
                &mut self.out.keys,
                &b.keys,
                &d.keys,
                from_file,
                Check::problems,
            ),
            Tied::Profiles => step(
                &mut self.out.profiles,
                &b.profiles,
                &d.profiles,
                from_file,
                |p: &Vec<Profile>| profiles::problems(p),
            ),
            Tied::DefaultProfile => step(
                &mut self.out.default_profile,
                &b.default_profile,
                &d.default_profile,
                from_file,
                no_rules,
            ),
        };
    }

    /// Applies the whole-file rules. When a pair does not fit: the second key
    /// is the error when it came from the file; else the first, when it came
    /// from the file, falls back too; else the second takes its default,
    /// which always fits. Each pass moves one key from the file to its kept
    /// value or from that to its default, so it ends.
    fn settle(&mut self) {
        for _ in 0..=2 * Tied::ALL.len() {
            let Some((pair, problem)) = Pair::ALL
                .iter()
                .find_map(|r| r.check(&self.out).map(|p| (*r, p)))
            else {
                return;
            };
            let (first, second) = pair.keys();
            if self.sources[second as usize] == Source::File {
                if let Some(e) = self.tied[second as usize].take() {
                    self.invalid(&e, problem);
                    self.tied[second as usize] = Some(e);
                }
                self.fall_back(second);
            } else if self.sources[first as usize] == Source::File {
                if let Some(e) = self.tied[first as usize].take() {
                    let p = Problem::new(format!(
                        "{} is not applied while {} has an error: {}",
                        first.name(),
                        second.name(),
                        problem.message
                    ));
                    self.invalid(&e, p);
                    self.tied[first as usize] = Some(e);
                }
                self.fall_back(first);
            } else {
                self.fall_back(second);
            }
        }
        // Not reached: the passes above always settle. The result must pass
        // the strict check whatever happens.
        if self.out.validate().is_err() {
            self.out.keys.clone_from(&self.defaults.keys);
            self.out.profiles.clone_from(&self.defaults.profiles);
            self.out
                .default_profile
                .clone_from(&self.defaults.default_profile);
        }
    }

    fn finish(mut self) -> Loaded {
        self.errors.sort_by_key(|(offset, _)| *offset);
        Loaded::new(self.out, self.errors.into_iter().map(|(_, e)| e).collect())
    }
}

/// Reads settings text over `base`; `path` is used only in error text.
///
/// Each top-level key is read by itself: one that fails keeps `base`'s
/// value, one missing from the file takes its default. Text that is not TOML
/// gives `base` unchanged and one error.
pub(crate) fn parse(path: &Path, text: &str, base: &Settings) -> Loaded {
    let doc = match DeTable::parse(text) {
        Ok(doc) => doc.into_inner(),
        Err(e) => {
            let (line, col) = e.span().map_or((1, 1), |s| line_col(text, s.start));
            let error = ConfigError::Parse {
                path: path.to_owned(),
                line,
                col,
                key: None,
                message: e.message().to_owned(),
            };
            return Loaded::new(base.clone(), vec![error]);
        }
    };
    let defaults = Settings::default();
    let mut loader = Loader::new(path, text, base, &defaults);
    for (key, value) in doc {
        let span = key.span();
        loader.key(key.get_ref(), span, value);
    }
    loader.settle();
    loader.finish()
}

/// Loads settings from `path` over `base`, the settings in use (the defaults
/// at start).
///
/// Each top-level key is read by itself. One that does not parse, or breaks
/// its range or consistency rules, keeps `base`'s value; every other key
/// loads. A key missing from the file takes its default, never `base`'s. A
/// missing file is all defaults and no error. A file that is not TOML, or
/// cannot be read, gives `base` unchanged and one error. The settings always
/// pass every whole-file rule (bindings resolve, profile shortcuts do not
/// clash with actions, `default_profile` names a profile).
///
/// Every error is returned, in file order, each with its line and column
/// and the top-level key it cost ([`ConfigError::key`]).
pub fn load(path: &Path, base: &Settings) -> Loaded {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(path, &text, base),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            Loaded::new(Settings::default(), Vec::new())
        }
        Err(source) => Loaded::new(
            base.clone(),
            vec![ConfigError::Io {
                path: path.to_owned(),
                source,
            }],
        ),
    }
}

/// The strict reading the tests use: the first error, else the settings.
#[cfg(test)]
pub(crate) fn load_strict(path: &Path) -> Result<Settings, ConfigError> {
    let loaded = load(path, &Settings::default());
    match loaded.errors.into_iter().next() {
        Some(e) => Err(e),
        None => Ok(loaded.settings),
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

    /// `value`'s file spelling, after writing it as `key = "<spelling>"` and
    /// checking the loader reads it back (through `field`) as `value`.
    fn read_back<T: Serialize + PartialEq + fmt::Debug + Copy>(
        dir: &tempfile::TempDir,
        key: &str,
        value: T,
        field: impl Fn(&Settings) -> T,
    ) -> String {
        let spelled = spelling(value);
        let p = write(dir, &format!("{key} = \"{spelled}\"\n"));
        assert_eq!(
            field(&load_strict(&p).unwrap()),
            value,
            "{key} = {spelled:?}"
        );
        spelled
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let s = load_strict(&dir.path().join("nope.toml")).unwrap();
        assert_eq!(s, Settings::default());
        assert_eq!(s.scrollback_lines, 10_000);
        assert_eq!(s.emoji_font, "Noto Color Emoji");
        assert_eq!(s.font.size_px, 14.0);
        assert_eq!(s.tabs.style, TabStyle::Wrap);
    }

    #[test]
    fn keyboard_settings_default_and_parse() {
        let dir = tempfile::tempdir().unwrap();
        let d = load_strict(&dir.path().join("none.toml")).unwrap().keyboard;
        assert!(d.kitty_protocol && d.ime);
        let p = write(&dir, "[keyboard]\nkitty_protocol = false\nime = false\n");
        let k = load_strict(&p).unwrap().keyboard;
        assert!(!k.kitty_protocol && !k.ime);
        let p = write(&dir, "[keyboard]\nbogus = true\n");
        assert!(load_strict(&p).is_err());
    }

    #[test]
    fn tab_position_parses_and_rejects_left() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            load_strict(&dir.path().join("none.toml"))
                .unwrap()
                .tabs
                .position,
            TabPosition::Top
        );
        let p = write(&dir, "[tabs]\nposition = \"bottom\"\n");
        assert_eq!(load_strict(&p).unwrap().tabs.position, TabPosition::Bottom);
        let p = write(&dir, "[tabs]\nposition = \"left\"\n");
        assert!(load_strict(&p).is_err());
    }

    #[test]
    fn opacity_range() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            (load_strict(&dir.path().join("none.toml"))
                .unwrap()
                .window
                .opacity
                - 1.0)
                .abs()
                < 1e-6
        );
        for ok in ["0.1", "0.85", "1.0"] {
            let p = write(&dir, &format!("[window]\nopacity = {ok}\n"));
            assert!(load_strict(&p).is_ok(), "{ok} should parse");
        }
        for bad in ["0.05", "1.5", "nan", "-1.0"] {
            let p = write(&dir, &format!("[window]\nopacity = {bad}\n"));
            assert!(load_strict(&p).is_err(), "{bad} should be rejected");
        }
        let p = write(&dir, "[window]\nbogus = 1\n");
        assert!(load_strict(&p).is_err());
    }

    #[test]
    fn cursor_style_parses() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            load_strict(&dir.path().join("none.toml"))
                .unwrap()
                .cursor
                .style,
            CursorStyle::Block
        );
        for (text, want) in [
            ("block", CursorStyle::Block),
            ("beam", CursorStyle::Beam),
            ("underline", CursorStyle::Underline),
        ] {
            let p = write(&dir, &format!("[cursor]\nstyle = \"{text}\"\n"));
            assert_eq!(load_strict(&p).unwrap().cursor.style, want);
            assert_eq!(
                read_back(&dir, "[cursor]\nstyle", want, |s| s.cursor.style),
                text
            );
        }
        let p = write(&dir, "[cursor]\nstyle = \"blink\"\n");
        assert!(load_strict(&p).is_err(), "blinking is not offered");
    }

    #[test]
    fn partial_file_merges_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(
            &dir,
            "scrollback_lines = 500\n[font]\nsize_px = 18.0\n[tabs]\nstyle = \"scroll\"\n[colors]\nscheme = \"gruvbox-dark\"\n",
        );
        let s = load_strict(&p).unwrap();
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
        match load_strict(&p).unwrap_err() {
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
            assert!(load_strict(&p).is_err(), "should reject {text:?}");
        }
    }

    #[test]
    fn named_scheme_selects_its_colors() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[colors]\nscheme = \"gruvbox-dark\"\n");
        let s = load_strict(&p).unwrap();
        assert_eq!(s.colors.background, Rgb(0x28, 0x28, 0x28));
        assert_eq!(s.colors, schemes::scheme("gruvbox-dark").unwrap());
    }

    #[test]
    fn scheme_name_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[colors]\nscheme = \"gruvbox-dark\"\n");
        assert_eq!(load_strict(&p).unwrap().colors.name(), "gruvbox-dark");
        let p = write(&dir, "");
        assert_eq!(load_strict(&p).unwrap().colors.name(), "crisp-dark");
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
            let msg = load_strict(&p).unwrap_err().to_string();
            let want =
                format!("colors.{key} was removed: colour overrides are gone; choose a `scheme`");
            assert!(msg.contains(&want), "{msg:?} lacks {want:?}");
        }
    }

    #[test]
    fn unknown_scheme_lists_the_names() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[colors]\nscheme = \"nope\"\n");
        let msg = load_strict(&p).unwrap_err().to_string();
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
        assert_eq!(load_strict(&p).unwrap().colors, ColorScheme::default());
    }

    #[test]
    fn unknown_key_in_colors_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(
            &dir,
            "[colors]\nscheme = \"gruvbox-dark\"\nforegrund = \"#000000\"\n",
        );
        assert!(matches!(load_strict(&p), Err(ConfigError::Parse { .. })));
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
        let s = load_strict(&p).unwrap();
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
        assert_eq!(load_strict(&p).unwrap().default_profile_index(), 1);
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
            let err = load_strict(&p).expect_err(&format!("should reject {text:?}")).to_string();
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
            let err = load_strict(&p)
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
        let err = load_strict(&p).expect_err("NUL in a name").to_string();
        assert!(err.contains("NUL"), "{err}");

        // At the limits it loads.
        let at = profile_a(&format!(
            "command = {}\nenv = {}\ncwd = \"/{}\"\n",
            toml_list(&x(MAX_PROFILE_TEXT), MAX_PROFILE_ARGS),
            toml_env(MAX_PROFILE_ENV, &x(MAX_PROFILE_TEXT)),
            x(MAX_PROFILE_TEXT - 1),
        ));
        load_strict(&write(&dir, &at)).expect("a profile at every limit loads");
    }

    #[test]
    fn profile_bindings_resolve_chords_to_indexes() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(
            &dir,
            "[[profiles]]\nname = \"A\"\n[[profiles]]\nname = \"B\"\nshortcut = \"ctrl+shift+l\"\n",
        );
        let s = load_strict(&p).unwrap();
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
        assert!(load_strict(&ok).is_ok());
        let bad = write(
            &dir,
            "[keys]\nnew_tab = \"ctrl+shift+k\"\n[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+k\"\n",
        );
        let err = load_strict(&bad).unwrap_err().to_string();
        assert!(err.contains("new_tab"), "{err}");
    }

    #[test]
    fn shell_integration_can_be_turned_off() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[shell_integration]\nenabled = false\n");
        assert!(!load_strict(&p).unwrap().shell_integration.enabled);
    }

    #[test]
    fn menus_settings_default_and_parse() {
        let d = Settings::default();
        assert!(d.menus.alt_tap);
        assert!(!d.menus.alt_letters);
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[menus]\nalt_letters = true\n");
        let s = load_strict(&p).unwrap();
        assert!(s.menus.alt_letters);
        assert!(s.menus.alt_tap, "an unset key keeps its default");
        let p = write(&dir, "[menus]\nalt_tap = false\n");
        assert!(!load_strict(&p).unwrap().menus.alt_tap);
        let p = write(&dir, "[menus]\nalt_tapp = false\n");
        assert!(load_strict(&p).is_err(), "an unknown key is rejected");
    }

    #[test]
    fn font_fallbacks_parse_and_validate() {
        assert_eq!(Settings::default().font.fallbacks, Vec::<String>::new());
        let dir = tempfile::tempdir().unwrap();
        let p = write(
            &dir,
            "[font]\nfallbacks = [\"Noto Sans Mono CJK SC\", \"Symbols Nerd Font\"]\n",
        );
        let s = load_strict(&p).unwrap();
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
        assert_eq!(
            load_strict(&p).unwrap().font.fallbacks.len(),
            MAX_FONT_FALLBACKS
        );
    }

    #[test]
    fn ligatures_default_off_and_parse() {
        assert!(!Settings::default().font.ligatures);
        assert!(!FontSettings::default().ligatures);
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[font]\nligatures = true\n");
        let s = load_strict(&p).unwrap();
        assert!(s.font.ligatures);
        assert_eq!(s.font.size_px, 14.0, "the other keys keep their defaults");
        let p = write(&dir, "[font]\nfamily = \"JetBrains Mono\"\n");
        assert!(!load_strict(&p).unwrap().font.ligatures, "unset stays off");
        let p = write(&dir, "[font]\nligatures = \"yes\"\n");
        assert!(load_strict(&p).is_err(), "not a bool");
        let p = write(&dir, "[font]\nligature = true\n");
        assert!(load_strict(&p).is_err(), "an unknown key is rejected");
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
            match load_strict(&p) {
                Err(ConfigError::Invalid { message, .. }) => {
                    assert!(message.contains(needle), "{message:?} lacks {needle:?}");
                }
                other => panic!("should reject {text:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn font_names_are_capped() {
        let dir = tempfile::tempdir().unwrap();
        let max = MAX_FONT_FALLBACK_BYTES;
        let a = |n: usize| "a".repeat(n);
        // "é" is two bytes: the cap counts bytes, not characters.
        let e = |n: usize| "é".repeat(n);
        for key in ["[font]\nfamily", "emoji_font"] {
            for name in [a(max), e(max / 2)] {
                let p = write(&dir, &format!("{key} = \"{name}\"\n"));
                load_strict(&p).unwrap_or_else(|err| {
                    panic!("{key} at {} bytes should load: {err}", name.len())
                });
            }
        }
        // An empty family is the system monospace font, as before.
        load_strict(&write(&dir, "[font]\nfamily = \"\"\n")).expect("an empty family loads");
        for (text, key, needle) in [
            (
                format!("[font]\nfamily = \"{}\"\n", a(max + 1)),
                "font",
                "128 bytes",
            ),
            (
                format!("[font]\nfamily = \"{}a\"\n", e(max / 2)),
                "font",
                "128 bytes",
            ),
            (
                "[font]\nfamily = \"Mono\\u0000Bold\"\n".to_owned(),
                "font",
                "NUL",
            ),
            (
                format!("emoji_font = \"{}\"\n", a(max + 1)),
                "emoji_font",
                "128 bytes",
            ),
            (
                format!("emoji_font = \"{}a\"\n", e(max / 2)),
                "emoji_font",
                "128 bytes",
            ),
            (
                "emoji_font = \"Noto\\u0000\"\n".to_owned(),
                "emoji_font",
                "NUL",
            ),
            ("emoji_font = \"\"\n".to_owned(), "emoji_font", "empty"),
        ] {
            let l = parse_over(&text, &Settings::default());
            assert_eq!(costs(&l), [Some(key)], "{text:.60?}: {:?}", l.errors);
            assert!(
                matches!(l.errors[0], ConfigError::Invalid { .. }),
                "{text:.60?}: {:?}",
                l.errors
            );
            let m = l.errors[0].to_string();
            assert!(m.contains(needle), "{text:.60?}: {m:.200} lacks {needle:?}");
            // The value's own place: line 2 for the family, line 1 for emoji_font.
            let line = if key == "font" { 2 } else { 1 };
            assert_eq!(place(&l.errors[0]).0, line, "{m:.200}");
            assert_eq!(l.settings, Settings::default(), "{text:.60?}");
        }
    }

    #[test]
    fn shell_arguments_are_capped() {
        let dir = tempfile::tempdir().unwrap();
        let x = |n: usize| "x".repeat(n);
        // "é" is two bytes: the cap counts bytes, not characters.
        let e = |n: usize| "é".repeat(n);
        for text in [
            format!("shell = {}\n", toml_list("a", MAX_PROFILE_ARGS)),
            format!("shell = [\"zsh\", \"{}\"]\n", x(MAX_PROFILE_TEXT)),
            format!("shell = [\"zsh\", \"{}\"]\n", e(MAX_PROFILE_TEXT / 2)),
        ] {
            load_strict(&write(&dir, &text))
                .unwrap_or_else(|err| panic!("{text:.60?} should load: {err:.200}"));
        }
        // Each refused, at the list or at the argument, costing only `shell`.
        for (text, needle, col) in [
            (
                format!("shell = {}\n", toml_list("a", MAX_PROFILE_ARGS + 1)),
                "arguments",
                9,
            ),
            (
                format!("shell = [\"zsh\", \"{}\"]\n", x(MAX_PROFILE_TEXT + 1)),
                "bytes",
                17,
            ),
            (
                format!("shell = [\"zsh\", \"{}x\"]\n", e(MAX_PROFILE_TEXT / 2)),
                "bytes",
                17,
            ),
            ("shell = [\"zsh\", \"a\\u0000b\"]\n".to_owned(), "NUL", 17),
        ] {
            let l = parse_over(&text, &Settings::default());
            assert_eq!(
                costs(&l),
                [Some("shell")],
                "{text:.60?}: {:.200?}",
                l.errors
            );
            let m = l.errors[0].to_string();
            assert!(m.contains(needle), "{text:.60?}: {m:.200} lacks {needle:?}");
            assert_eq!(place(&l.errors[0]), (1, col), "{m:.200}");
            assert_eq!(l.settings.shell, None, "{text:.60?}");
        }
    }

    #[test]
    fn every_top_level_key_loads_into_its_field() {
        // Every top-level key, each set to a valid value other than its default.
        let text = "\
scrollback_lines = 500
emoji_font = \"Twemoji\"
shell = [\"/bin/zsh\"]
default_profile = \"B\"
new_terminal = \"window\"
[font]
size_px = 16.0
[colors]
scheme = \"gruvbox-dark\"
[tabs]
style = \"scroll\"
[cursor]
style = \"beam\"
[keyboard]
ime = false
[keys]
new_tab = \"ctrl+shift+k\"
[[profiles]]
name = \"A\"
[[profiles]]
name = \"B\"
[shell_integration]
enabled = false
[menus]
alt_letters = true
[window]
opacity = 0.5
[workspaces]
auto_per_repo = true
[status]
busy_min_secs = 5
[activity_panel]
width_px = 400.0
[overview]
rows = \"one-line\"
[notifications]
working = true
[tray]
enabled = false
";
        let l = parse_over(text, &Settings::default());
        assert!(l.errors.is_empty(), "{:?}", l.errors);
        let d = Settings::default();
        // No `..`: a new field does not compile until it is set above, and a
        // key the loader has no arm for is "unknown" and keeps its default.
        let Settings {
            font,
            colors,
            tabs,
            cursor,
            keyboard,
            scrollback_lines,
            emoji_font,
            keys,
            shell,
            profiles,
            default_profile,
            shell_integration,
            menus,
            window,
            new_terminal,
            workspaces,
            status,
            activity_panel,
            overview,
            notifications,
            tray,
        } = &l.settings;
        for (key, differs) in [
            ("font", *font != d.font),
            ("colors", *colors != d.colors),
            ("tabs", *tabs != d.tabs),
            ("cursor", *cursor != d.cursor),
            ("keyboard", *keyboard != d.keyboard),
            ("scrollback_lines", *scrollback_lines != d.scrollback_lines),
            ("emoji_font", *emoji_font != d.emoji_font),
            ("keys", *keys != d.keys),
            ("shell", *shell != d.shell),
            ("profiles", *profiles != d.profiles),
            ("default_profile", *default_profile != d.default_profile),
            (
                "shell_integration",
                *shell_integration != d.shell_integration,
            ),
            ("menus", *menus != d.menus),
            ("window", *window != d.window),
            ("new_terminal", *new_terminal != d.new_terminal),
            ("workspaces", *workspaces != d.workspaces),
            ("status", *status != d.status),
            ("activity_panel", *activity_panel != d.activity_panel),
            ("overview", *overview != d.overview),
            ("notifications", *notifications != d.notifications),
            ("tray", *tray != d.tray),
        ] {
            assert!(differs, "{key} kept its default");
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
        let s = load_strict(&p).unwrap();
        assert_eq!(s.new_terminal, NewTerminal::Window);
        assert_eq!(s.workspaces.window_mode, WindowMode::Switcher);
        assert!(s.workspaces.auto_per_repo);
        assert_eq!(
            read_back(&dir, "new_terminal", NewTerminal::Window, |s| s
                .new_terminal),
            "window"
        );
        assert_eq!(
            read_back(
                &dir,
                "[workspaces]\nwindow_mode",
                WindowMode::Switcher,
                |s| { s.workspaces.window_mode }
            ),
            "switcher"
        );
    }

    #[test]
    fn window_mode_single_parses() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(&dir, "[workspaces]\nwindow_mode = \"single\"\n");
        let s = load_strict(&p).unwrap();
        assert_eq!(s.workspaces.window_mode, WindowMode::Single);
        assert_eq!(
            read_back(&dir, "[workspaces]\nwindow_mode", WindowMode::Single, |s| {
                s.workspaces.window_mode
            }),
            "single"
        );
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
        let s = load_strict(&p).unwrap();
        assert_eq!(s.status.long_running_secs, 1);
        assert_eq!(s.status.quiet_after_secs, 86_400);
        assert_eq!(s.status.busy_min_secs, 2);
        for key in ["long_running_secs", "quiet_after_secs", "busy_min_secs"] {
            for bad in [0, 86_401] {
                let p = write(&dir, &format!("[status]\n{key} = {bad}\n"));
                match load_strict(&p).unwrap_err() {
                    ConfigError::Invalid { message, .. } => {
                        assert!(message.contains(key), "{message}");
                    }
                    e => panic!("{key} = {bad}: unexpected {e:?}"),
                }
            }
        }
        let p = write(&dir, "[status]\nbogus = 1\n");
        assert!(matches!(load_strict(&p), Err(ConfigError::Parse { .. })));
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
        let s = load_strict(&p).unwrap().activity_panel;
        assert_eq!(s.side, PanelSide::Left);
        assert_eq!(s.width_px, 160.0);
        assert!(!s.open_for_agents);
        let p = write(&dir, "[activity_panel]\nwidth_px = 1200.0\n");
        let s = load_strict(&p).unwrap().activity_panel;
        assert_eq!((s.side, s.width_px), (PanelSide::Right, 1200.0));
        for bad in ["159.9", "1200.5", "nan", "inf", "-360.0"] {
            let p = write(&dir, &format!("[activity_panel]\nwidth_px = {bad}\n"));
            match load_strict(&p).unwrap_err() {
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
                matches!(load_strict(&p), Err(ConfigError::Parse { .. })),
                "should reject {text:?}"
            );
        }
    }

    #[test]
    fn overview_rows_defaults_to_auto() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::default().overview.rows, RowLayout::Auto);
        let p = write(&dir, "scrollback_lines = 500\n");
        assert_eq!(load_strict(&p).unwrap().overview.rows, RowLayout::Auto);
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
            assert_eq!(load_strict(&p).unwrap().overview.rows, want, "{text}");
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
            match load_strict(&p).unwrap_err() {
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
        let s = load_strict(&p).unwrap();
        assert_eq!(s.notifications.when, crate::NotifyWhen::Always);
        assert!(!s.notifications.program);
        assert!(s.notifications.gone_quiet);
        assert!(s.notifications.done, "unset keys keep their defaults");
        assert!(!s.tray.enabled);
        let p = write(&dir, "[notifications]\nseen = true\n");
        let err = load_strict(&p).unwrap_err().to_string();
        assert!(err.contains("seen"), "{err}");
        let p = write(&dir, "[notifications]\nwhen = \"never\"\n");
        assert!(load_strict(&p).is_err());
        let p = write(&dir, "[tray]\nbogus = 1\n");
        assert!(load_strict(&p).is_err());
    }

    // ---- One bad key costs only itself (#204) ----

    /// The pure loader over `text`, as if read from `config.toml`.
    fn parse_over(text: &str, base: &Settings) -> Loaded {
        parse(Path::new("config.toml"), text, base)
    }

    /// The top-level key each error cost, in the order returned.
    fn costs(l: &Loaded) -> Vec<Option<&str>> {
        l.errors.iter().map(ConfigError::key).collect()
    }

    /// An error's 1-based line and column.
    fn place(e: &ConfigError) -> (usize, usize) {
        match e {
            ConfigError::Parse { line, col, .. } | ConfigError::Invalid { line, col, .. } => {
                (*line, *col)
            }
            e => panic!("no place: {e:?}"),
        }
    }

    /// A base that differs from the defaults: font size 20 and `new_tab`
    /// moved to Ctrl+Shift+K.
    fn moved_base() -> Settings {
        let mut b = Settings::default();
        b.font.size_px = 20.0;
        b.keys
            .0
            .insert("new_tab".to_owned(), "ctrl+shift+k".to_owned());
        assert!(b.validate().is_ok());
        b
    }

    const GOOD_TOP: &str = "shell = [\"/bin/zsh\", \"-l\"]\nscrollback_lines = 500\n";
    const GOOD_NOTIFY: &str = "[notifications]\nenabled = false\n";
    const BAD_KEYS: &str = "[keys]\nnew_tab = \"ctrl+t\"\n";
    const BAD_COLORS: &str = "[colors]\nscheme = \"gruvbox-dark\"\nforegrund = \"#000000\"\n";

    /// The good keys of the fixtures came through.
    fn assert_good_loaded(s: &Settings, text: &str) {
        assert_eq!(
            s.shell.as_deref(),
            Some(&["/bin/zsh".to_owned(), "-l".to_owned()][..]),
            "{text}"
        );
        assert_eq!(s.scrollback_lines, 500, "{text}");
        assert!(!s.notifications.enabled, "{text}");
    }

    #[test]
    fn one_bad_table_costs_only_itself() {
        let d = Settings::default();
        // The bad tables first and last, both ways round.
        for (text, want) in [
            (
                format!("{GOOD_TOP}{BAD_KEYS}{GOOD_NOTIFY}{BAD_COLORS}"),
                [Some("keys"), Some("colors")],
            ),
            (
                format!("{GOOD_TOP}{BAD_COLORS}{GOOD_NOTIFY}{BAD_KEYS}"),
                [Some("colors"), Some("keys")],
            ),
        ] {
            let l = parse_over(&text, &d);
            assert_good_loaded(&l.settings, &text);
            assert_eq!(l.settings.keys, d.keys, "{text}");
            assert_eq!(l.settings.colors, d.colors, "{text}");
            assert_eq!(costs(&l), want, "{text}: {:?}", l.errors);
        }
        // The inline and the dotted forms of a table.
        for bad in ["font = { size_px = 999.0 }\n", "font.size_px = 999.0\n"] {
            let text = format!("{GOOD_TOP}{bad}{GOOD_NOTIFY}");
            let l = parse_over(&text, &d);
            assert_good_loaded(&l.settings, &text);
            assert_eq!(l.settings.font, d.font, "{text}");
            assert_eq!(costs(&l), [Some("font")], "{text}");
            assert!(matches!(l.errors[0], ConfigError::Invalid { .. }), "{text}");
            // The value's own place: the inline table's, the dotted key's.
            let want = if bad.starts_with("font =") {
                (3, 20)
            } else {
                (3, 16)
            };
            assert_eq!(place(&l.errors[0]), want, "{text}: {:?}", l.errors);
        }
        // A top-level value of the wrong type.
        let text = format!("emoji_font = 3\n{GOOD_TOP}{GOOD_NOTIFY}");
        let l = parse_over(&text, &d);
        assert_good_loaded(&l.settings, &text);
        assert_eq!(l.settings.emoji_font, d.emoji_font);
        assert_eq!(costs(&l), [Some("emoji_font")]);
        assert_eq!(place(&l.errors[0]), (1, 14), "{:?}", l.errors);
        // An unknown top-level key is one error and costs nothing.
        let text = format!("scrolback = 3\n{GOOD_TOP}{GOOD_NOTIFY}");
        let l = parse_over(&text, &d);
        assert_good_loaded(&l.settings, &text);
        assert_eq!(costs(&l), [Some("scrolback")]);
        assert_eq!(place(&l.errors[0]), (1, 1));
        assert!(
            l.errors[0].to_string().contains("scrolback"),
            "{}",
            l.errors[0]
        );
    }

    #[test]
    fn every_key_problem_is_placed_at_its_own_override() {
        let d = Settings::default();
        // Each error is at its own override's value, not at another action's
        // whose name the message happens to contain.
        let text = "[keys]\nbogus = \"ctrl+shift+k\"\nnew_tab = \"t\"\nclose_pane = \"ctrl+shift+bogus\"\ncopy = \"ctrl+shift+v\"\n";
        let l = parse_over(text, &d);
        let places: Vec<_> = l.errors.iter().map(place).collect();
        assert_eq!(l.errors.len(), 4, "{:?}", l.errors);
        assert_eq!(places, [(2, 9), (3, 11), (4, 14), (5, 8)], "{:?}", l.errors);
    }

    #[test]
    fn a_profile_shortcut_none_stays_an_error() {
        let l = parse_over(
            "[[profiles]]\nname = \"A\"\nshortcut = \"none\"\n",
            &Settings::default(),
        );
        assert_eq!(l.errors.len(), 1, "{:?}", l.errors);
        assert_eq!(place(&l.errors[0]), (3, 12), "{:?}", l.errors);
        let m = l.errors[0].to_string();
        assert!(m.contains("unknown key \"none\""), "{m}");
    }

    #[test]
    fn every_error_is_reported_with_its_place() {
        let d = Settings::default();
        // Three errors in three tables, in file order; a range error has a place.
        let text =
            "[font]\nsize_px = 999.0\n[cursor]\nstyle = \"blink\"\n[window]\nopacity = 7.0\n";
        let l = parse_over(text, &d);
        assert_eq!(
            costs(&l),
            [Some("font"), Some("cursor"), Some("window")],
            "{:?}",
            l.errors
        );
        let places: Vec<_> = l.errors.iter().map(place).collect();
        assert_eq!(places, [(2, 11), (4, 9), (6, 11)], "{:?}", l.errors);
        assert!(matches!(l.errors[0], ConfigError::Invalid { .. }));
        assert!(matches!(l.errors[1], ConfigError::Parse { .. }));
        let first = l.errors[0].to_string();
        assert!(first.starts_with("config.toml:2:11: "), "{first}");
        assert!(first.contains("font.size_px"), "{first}");
        // Multi-byte text before the column: columns count characters.
        let l = parse_over("font = { family = \"Ünïcødé\", size_px = 999.0 }\n", &d);
        assert_eq!(l.errors.iter().map(place).collect::<Vec<_>>(), [(1, 40)]);
        // CRLF line endings.
        let l = parse_over("scrollback_lines = 5\r\n[window]\r\nopacity = 7.0\r\n", &d);
        assert_eq!(l.settings.scrollback_lines, 5);
        assert_eq!(l.errors.iter().map(place).collect::<Vec<_>>(), [(3, 11)]);
        // Two rules that fail after parsing, in one table: both reported.
        let l = parse_over(
            "[status]\nlong_running_secs = 0\nquiet_after_secs = 86401\n",
            &d,
        );
        assert_eq!(costs(&l), [Some("status"), Some("status")]);
        assert_eq!(
            l.errors.iter().map(place).collect::<Vec<_>>(),
            [(2, 21), (3, 20)]
        );
        assert_eq!(l.settings.status, d.status);
    }

    #[test]
    fn a_missing_key_takes_its_default_not_the_base() {
        let base = moved_base();
        let l = parse_over("scrollback_lines = 500\n", &base);
        assert!(l.errors.is_empty(), "{:?}", l.errors);
        assert_eq!(l.settings.scrollback_lines, 500);
        assert_eq!(l.settings.font, FontSettings::default());
        assert_eq!(l.settings.keys, KeyOverrides::default());
        // An empty file: all defaults, no error.
        let l = parse_over("", &base);
        assert!(l.errors.is_empty(), "{:?}", l.errors);
        assert_eq!(l.settings, Settings::default());
        // A missing file: the same.
        let dir = tempfile::tempdir().unwrap();
        let l = load(&dir.path().join("nope.toml"), &base);
        assert!(l.errors.is_empty(), "{:?}", l.errors);
        assert_eq!(l.settings, Settings::default());
    }

    #[test]
    fn a_failing_key_keeps_the_base_value() {
        let base = moved_base();
        let text =
            "scrollback_lines = 500\n[font]\nsize_px = 999.0\n[keys]\nnew_tab = \"ctrl+t\"\n";
        let l = parse_over(text, &base);
        assert_eq!(l.settings.scrollback_lines, 500);
        assert_eq!(l.settings.font, base.font);
        assert_eq!(l.settings.keys, base.keys);
        assert_eq!(costs(&l), [Some("font"), Some("keys")], "{:?}", l.errors);
        assert_eq!(place(&l.errors[1]), (5, 11), "{:?}", l.errors);
    }

    #[test]
    fn not_toml_keeps_the_base_whole() {
        let base = moved_base();
        for text in [
            "scrollback_lines = \n",
            // A duplicate table header.
            "[font]\nsize_px = 15.0\n[font]\nsize_px = 16.0\n",
        ] {
            let l = parse_over(text, &base);
            assert_eq!(l.settings, base, "{text}");
            assert_eq!(costs(&l), [None], "{text}: {:?}", l.errors);
            assert!(matches!(l.errors[0], ConfigError::Parse { .. }), "{text}");
        }
        // A directory at the path: an I/O error.
        let dir = tempfile::tempdir().unwrap();
        let l = load(dir.path(), &base);
        assert_eq!(l.settings, base);
        assert_eq!(costs(&l), [None]);
        assert!(
            matches!(l.errors[0], ConfigError::Io { .. }),
            "{:?}",
            l.errors
        );
    }

    #[test]
    fn the_result_always_validates() {
        let d = Settings::default();
        let moved = moved_base();
        // A base whose profile takes Ctrl+Shift+J.
        let with_profile = Settings {
            profiles: vec![Profile {
                name: "A".to_owned(),
                shortcut: Some("ctrl+shift+j".to_owned()),
                ..Profile::default()
            }],
            ..Settings::default()
        };
        assert!(with_profile.validate().is_ok());
        let fixtures: Vec<(String, &Settings)> = vec![
            (format!("{GOOD_TOP}{BAD_KEYS}{GOOD_NOTIFY}{BAD_COLORS}"), &d),
            ("font.size_px = 999.0\n".to_owned(), &moved),
            ("scrollback_lines = \n".to_owned(), &moved),
            (String::new(), &moved),
            (
                "[keys]\nnew_tab = \"ctrl+shift+k\"\n[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+k\"\n"
                    .to_owned(),
                &d,
            ),
            // `[keys]` loads and `[[profiles]]` fails, over a base whose
            // profile shortcut is the chord `[keys]` just took.
            (
                "[keys]\nnew_tab = \"ctrl+shift+j\"\n[[profiles]]\nname = \"\"\n".to_owned(),
                &with_profile,
            ),
            // `default_profile` names a profile only the failed list had.
            (
                "default_profile = \"Logs\"\n[[profiles]]\nname = \"Logs\"\nicon = \"abcdef\"\n"
                    .to_owned(),
                &d,
            ),
            // An empty profile list.
            ("profiles = []\n".to_owned(), &with_profile),
        ];
        for (text, base) in &fixtures {
            let l = parse_over(text, base);
            assert_eq!(l.settings.validate(), Ok(()), "{text}: {:?}", l.errors);
        }

        let l = parse_over(&fixtures[5].0, &with_profile);
        assert_eq!(l.settings.profiles, with_profile.profiles);
        assert_eq!(
            l.settings.keys, with_profile.keys,
            "the other key falls back"
        );
        assert_eq!(
            costs(&l),
            [Some("keys"), Some("profiles")],
            "{:?}",
            l.errors
        );

        let l = parse_over(&fixtures[6].0, &d);
        assert_eq!(l.settings.profiles, d.profiles);
        assert_eq!(l.settings.default_profile, None);
        assert_eq!(
            costs(&l),
            [Some("default_profile"), Some("profiles")],
            "{:?}",
            l.errors
        );

        let l = parse_over(&fixtures[7].0, &with_profile);
        assert_eq!(l.settings.profiles, with_profile.profiles);
        assert_eq!(costs(&l), [Some("profiles")]);

        // Both from the file: the profile's shortcut is the error.
        let l = parse_over(&fixtures[4].0, &d);
        assert_eq!(
            l.settings.keys.0.get("new_tab").map(String::as_str),
            Some("ctrl+shift+k")
        );
        assert_eq!(l.settings.profiles, d.profiles);
        assert_eq!(costs(&l), [Some("profiles")]);
        assert_eq!(place(&l.errors[0]), (5, 12), "{:?}", l.errors);
    }
}
