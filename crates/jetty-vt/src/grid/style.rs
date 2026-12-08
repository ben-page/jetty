//! `Style` and the interning table that gives each distinct style a terminal-wide id.

use std::collections::BTreeMap;

/// A style's id, unique within one terminal. It is 32 bits wide, so no realistic stream exhausts it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StyleId(pub(crate) u32);

impl StyleId {
    /// The id of `Style::default()`.
    pub const DEFAULT: Self = Self(0);
}

/// A color as the application asked for it; the host resolves palette references.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Color {
    /// The terminal's default foreground, background or underline color.
    #[default]
    Default,
    /// An entry of the 256-color palette.
    Indexed(u8),
    /// A direct color.
    Rgb(u8, u8, u8),
}

flags! {
    /// Text attributes that are plain on/off switches.
    pub struct Attrs(u8) {
        /// Bold (SGR 1).
        BOLD = 1,
        /// Faint (SGR 2).
        FAINT = 2,
        /// Italic (SGR 3).
        ITALIC = 4,
        /// Foreground and background swapped (SGR 7).
        INVERSE = 8,
        /// Invisible text (SGR 8).
        HIDDEN = 16,
        /// Strikethrough (SGR 9).
        STRIKE = 32,
    }
}

/// The underline drawn under a cell's text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Underline {
    /// No underline.
    #[default]
    None,
    /// A single line.
    Single,
    /// Two lines.
    Double,
    /// A wavy line.
    Curly,
    /// A dotted line.
    Dotted,
    /// A dashed line.
    Dashed,
}

/// How a cell blinks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Blink {
    /// Steady.
    #[default]
    None,
    /// Slow blink (SGR 5).
    Slow,
    /// Rapid blink (SGR 6).
    Rapid,
}

/// Everything about how a cell is drawn except its character.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Style {
    /// Foreground color.
    pub fg: Color,
    /// Background color.
    pub bg: Color,
    /// Underline color; `Default` follows the foreground.
    pub underline_color: Color,
    /// On/off attributes.
    pub attrs: Attrs,
    /// Underline shape.
    pub underline: Underline,
    /// Blink rate.
    pub blink: Blink,
}

const DEFAULT_STYLE: Style = Style {
    fg: Color::Default,
    bg: Color::Default,
    underline_color: Color::Default,
    attrs: Attrs::empty(),
    underline: Underline::None,
    blink: Blink::None,
};

/// The styles of one terminal, interned: equal styles share an id.
#[derive(Debug)]
pub struct Styles {
    by_id: Vec<Style>,
    #[cfg_attr(not(test), expect(dead_code, reason = "used by plan 02"))]
    ids: BTreeMap<Style, StyleId>,
}

impl Styles {
    /// A table holding only the default style.
    pub(crate) fn new() -> Self {
        Self {
            by_id: vec![DEFAULT_STYLE],
            ids: BTreeMap::from([(DEFAULT_STYLE, StyleId::DEFAULT)]),
        }
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by plan 02"))]
    /// The id of `style`, adding it to the table when new.
    pub(crate) fn intern(&mut self, style: &Style) -> StyleId {
        if let Some(&id) = self.ids.get(style) {
            return id;
        }
        let Ok(next) = u32::try_from(self.by_id.len()) else {
            return StyleId::DEFAULT;
        };
        let id = StyleId(next);
        self.by_id.push(*style);
        self.ids.insert(*style, id);
        id
    }

    /// The style with this id; an unknown id reads as the default style.
    #[must_use]
    pub fn get(&self, id: StyleId) -> &Style {
        usize::try_from(id.0)
            .ok()
            .and_then(|index| self.by_id.get(index))
            .unwrap_or(&DEFAULT_STYLE)
    }

    /// How many distinct styles the table holds, the default included.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    /// Always false: the default style is always present.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_style_is_the_default_id() {
        let mut styles = Styles::new();
        assert_eq!(styles.len(), 1);
        let bold = Style {
            attrs: Attrs::BOLD,
            ..Style::default()
        };
        let bold_id = styles.intern(&bold);
        assert_eq!(*styles.get(StyleId::DEFAULT), Style::default());
        assert_eq!(*styles.get(bold_id), bold);
    }

    #[test]
    fn equal_styles_share_an_id() {
        let mut styles = Styles::new();
        let bold = Style {
            attrs: Attrs::BOLD,
            ..Style::default()
        };
        let first = styles.intern(&bold);
        assert_eq!(styles.intern(&bold), first);
        assert_ne!(first, StyleId::DEFAULT);
        assert_eq!(styles.len(), 2);
    }

    #[test]
    fn ids_pass_65536() {
        let mut styles = Styles::new();
        let style = |n: u32| {
            let [_, r, g, b] = n.to_be_bytes();
            Style {
                fg: Color::Rgb(r, g, b),
                ..Style::default()
            }
        };
        let ids: Vec<StyleId> = (1..=70_000).map(|n| styles.intern(&style(n))).collect();
        assert_eq!(styles.len(), 70_001);
        for (n, id) in (1..=70_000).zip(ids) {
            assert_eq!(*styles.get(id), style(n));
        }
    }

    #[test]
    fn unknown_id_reads_as_default() {
        let mut styles = Styles::new();
        styles.intern(&Style {
            attrs: Attrs::BOLD,
            ..Style::default()
        });
        assert_eq!(*styles.get(StyleId(9)), Style::default());
    }
}
