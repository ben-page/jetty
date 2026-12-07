//! Settings types, defaults, loading and validation.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::keys;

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
    fn parse(s: &str) -> Result<Self, String> {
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
    /// Font family; `None` selects the system monospace font.
    pub family: Option<String>,
    /// Size in pixels (4.0..=200.0). Default 14.0.
    pub size_px: f32,
}

impl Default for FontSettings {
    fn default() -> Self {
        Self {
            family: None,
            size_px: 14.0,
        }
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

/// Tab bar settings.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct TabSettings {
    /// Overflow behaviour.
    pub style: TabStyle,
}

/// Terminal colors.
///
/// Defaults are the v0 spike palette: foreground `#d8d8d8`, background
/// `#181818`, the spike's 16 ANSI colors, cursor `#d8d8d8` (same as the
/// foreground) and selection `#373b41` (a muted blue-grey that keeps text
/// readable on the default background).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct ColorScheme {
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
            foreground: p(0xd8, 0xd8, 0xd8),
            background: p(0x18, 0x18, 0x18),
            cursor: p(0xd8, 0xd8, 0xd8),
            selection: p(0x37, 0x3b, 0x41),
            palette: [
                p(0x1d, 0x1f, 0x21),
                p(0xcc, 0x66, 0x66),
                p(0xb5, 0xbd, 0x68),
                p(0xf0, 0xc6, 0x74),
                p(0x81, 0xa2, 0xbe),
                p(0xb2, 0x94, 0xbb),
                p(0x8a, 0xbe, 0xb7),
                p(0xc5, 0xc8, 0xc6),
                p(0x66, 0x66, 0x66),
                p(0xd5, 0x4e, 0x53),
                p(0xb9, 0xca, 0x4a),
                p(0xe7, 0xc5, 0x47),
                p(0x7a, 0xa6, 0xda),
                p(0xc3, 0x97, 0xd8),
                p(0x70, 0xc0, 0xb1),
                p(0xea, 0xea, 0xea),
            ],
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
    /// Scrollback history per terminal (at most 1,000,000). Default 10,000.
    pub scrollback_lines: usize,
    /// Emoji font family. Default `Noto Color Emoji`.
    pub emoji_font: String,
    /// Key binding overrides.
    pub keys: KeyOverrides,
    /// Program and arguments to run instead of the login shell.
    pub shell: Option<Vec<String>>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            font: FontSettings::default(),
            colors: ColorScheme::default(),
            tabs: TabSettings::default(),
            scrollback_lines: 10_000,
            emoji_font: "Noto Color Emoji".to_owned(),
            keys: KeyOverrides::default(),
            shell: None,
        }
    }
}

const MAX_SCROLLBACK: usize = 1_000_000;

impl Settings {
    /// Checks value ranges and that the key bindings resolve.
    fn validate(&self) -> Result<(), String> {
        if !(4.0..=200.0).contains(&self.font.size_px) {
            return Err(format!(
                "font.size_px {} is out of range 4.0..=200.0",
                self.font.size_px
            ));
        }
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
        keys::bindings(&self.keys).map_err(|e| e.to_string())?;
        Ok(())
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
    fn partial_file_merges_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let p = write(
            &dir,
            "scrollback_lines = 500\n[font]\nsize_px = 18.0\n[tabs]\nstyle = \"scroll\"\n[colors]\nbackground = \"#000000\"\n",
        );
        let s = load(&p).unwrap();
        assert_eq!(s.scrollback_lines, 500);
        assert_eq!(s.font.size_px, 18.0);
        assert_eq!(s.font.family, None);
        assert_eq!(s.tabs.style, TabStyle::Scroll);
        assert_eq!(s.colors.background, Rgb(0, 0, 0));
        assert_eq!(s.colors.foreground, ColorScheme::default().foreground);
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
            "[colors]\nbackground = \"red\"\n",
            "[colors]\nbackground = \"#12345\"\n",
            "[font]\nsize_px = 3.0\n",
            "[font]\nsize_px = 201.0\n",
            "scrollback_lines = 1000001\n",
            "[keys]\nnew_tab = \"ctrl+t\"\n",
            "[keys]\nbogus = \"ctrl+shift+t\"\n",
            "shell = []\n",
            "[colors]\npalette = [\"#000000\"]\n",
        ] {
            let p = write(&dir, text);
            assert!(load(&p).is_err(), "should reject {text:?}");
        }
    }

    #[test]
    fn rgb_roundtrip() {
        assert_eq!(Rgb::parse("#0aFF10").unwrap(), Rgb(10, 255, 16));
        assert_eq!(Rgb(10, 255, 16).to_string(), "#0aff10");
    }
}
