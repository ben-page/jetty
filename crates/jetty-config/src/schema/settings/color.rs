//! Colors: an sRGB value and the terminal's color scheme (`[colors]`).

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::sections::Check;
use crate::schema::schemes;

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
            palette: crate::schema::schemes::CRISP_DARK_PALETTE,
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
