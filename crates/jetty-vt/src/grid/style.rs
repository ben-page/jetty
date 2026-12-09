//! `Style` and the interning table that gives each distinct style a terminal-wide id.

use std::collections::BTreeMap;

use super::LinkId;

/// A style's id, unique within one terminal. It is 32 bits wide, so no realistic stream exhausts it. The ids of
/// styles no cell uses are reused after a collection, so an id is valid only while the terminal is held.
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
    /// The OSC 8 link the text carries. SGR never changes it, and blanks never carry one.
    pub link: Option<LinkId>,
}

const DEFAULT_STYLE: Style = Style {
    fg: Color::Default,
    bg: Color::Default,
    underline_color: Color::Default,
    attrs: Attrs::empty(),
    underline: Underline::None,
    blink: Blink::None,
    link: None,
};

/// The slots a table keeps before it first collects, and the smallest size a collection sets for the next one.
const COLLECT_FLOOR: usize = 1 << 16;

/// The styles of one terminal, interned: equal styles share an id.
///
/// The table has no fixed capacity. A collection (see [`Styles::collect`]) frees the styles no cell uses, and their
/// ids are reused afterwards: read a cell's style while holding the terminal and never keep a [`StyleId`] across
/// feeds.
#[derive(Debug)]
pub struct Styles {
    slots: Vec<Style>,
    index: BTreeMap<Style, StyleId>,
    /// Unused ids below `slots.len()`, descending, so `pop` yields the lowest.
    free: Vec<u32>,
    collect_at: usize,
    /// One bit per slot; reused by every collection.
    marks: Vec<u64>,
}

impl Styles {
    /// A table holding only the default style.
    pub(crate) fn new() -> Self {
        Self {
            slots: vec![DEFAULT_STYLE],
            index: BTreeMap::from([(DEFAULT_STYLE, StyleId::DEFAULT)]),
            free: Vec::new(),
            collect_at: COLLECT_FLOOR,
            marks: Vec::new(),
        }
    }

    /// The id of `style`: its existing id, else the lowest free id, else a new one.
    pub(crate) fn intern(&mut self, style: &Style) -> StyleId {
        if let Some(&id) = self.index.get(style) {
            return id;
        }
        let id = if let Some(id) = self.free.pop() {
            self.slots[id as usize] = *style;
            id
        } else {
            let Ok(next) = u32::try_from(self.slots.len()) else {
                return StyleId::DEFAULT;
            };
            self.slots.push(*style);
            next
        };
        let id = StyleId(id);
        self.index.insert(*style, id);
        id
    }

    /// The style with this id; an unknown or freed id reads as the default style.
    #[must_use]
    pub fn get(&self, id: StyleId) -> &Style {
        usize::try_from(id.0)
            .ok()
            .and_then(|index| self.slots.get(index))
            .unwrap_or(&DEFAULT_STYLE)
    }

    /// How many distinct styles the table holds, the default included.
    #[must_use]
    pub fn len(&self) -> usize {
        self.slots.len() - self.free.len()
    }

    /// Always false: the default style is always present.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        false
    }

    /// Whether the table has grown past twice its size at the last collection (and past the floor).
    #[must_use]
    pub(crate) fn wants_collect(&self) -> bool {
        self.len() > self.collect_at
    }

    /// Frees every style except the default and those `live` yields; ids past the table are ignored.
    ///
    /// Freed ids are reused by later interning. The next collection is due at twice the live size, never below
    /// [`COLLECT_FLOOR`].
    pub(crate) fn collect(&mut self, live: impl IntoIterator<Item = StyleId>) {
        let slots = self.slots.len();
        self.marks.clear();
        self.marks.resize(slots.div_ceil(64), 0);
        self.mark(0);
        for id in live {
            match usize::try_from(id.0) {
                Ok(id) if id < slots => self.mark(id),
                _ => {}
            }
        }
        for id in 1..slots {
            if self.is_marked(id) {
                continue;
            }
            let style = std::mem::replace(&mut self.slots[id], DEFAULT_STYLE);
            if style != DEFAULT_STYLE {
                self.index.remove(&style);
            }
        }
        let used = (0..slots)
            .rev()
            .find(|&id| self.is_marked(id))
            .map_or(1, |id| id + 1);
        self.slots.truncate(used);
        let mut free = std::mem::take(&mut self.free);
        free.clear();
        free.extend(
            (1..used)
                .rev()
                .filter(|&id| !self.is_marked(id))
                .filter_map(|id| u32::try_from(id).ok()),
        );
        self.free = free;
        if self.slots.capacity() > 4 * self.slots.len() {
            self.slots.shrink_to_fit();
        }
        self.collect_at = COLLECT_FLOOR.max(2 * self.len());
    }

    /// The links the held styles refer to; a link shared by several styles is yielded once per style.
    pub(crate) fn links(&self) -> impl Iterator<Item = LinkId> + '_ {
        self.slots.iter().filter_map(|style| style.link)
    }

    fn mark(&mut self, id: usize) {
        self.marks[id / 64] |= 1 << (id % 64);
    }

    fn is_marked(&self, id: usize) -> bool {
        self.marks[id / 64] & (1 << (id % 64)) != 0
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

    fn colored(n: u32) -> Style {
        let [_, r, g, b] = n.to_be_bytes();
        Style {
            fg: Color::Rgb(r, g, b),
            ..Style::default()
        }
    }

    #[test]
    fn collect_frees_styles_no_cell_uses() {
        let mut styles = Styles::new();
        let a = styles.intern(&colored(1));
        let b = styles.intern(&colored(2));
        styles.intern(&colored(3));
        styles.collect([a]);
        assert_eq!(styles.len(), 2);
        assert_eq!(*styles.get(b), Style::default());
        assert_eq!(*styles.get(a), colored(1));
    }

    #[test]
    fn collect_keeps_the_default() {
        let mut styles = Styles::new();
        styles.intern(&colored(1));
        styles.collect([]);
        assert_eq!(styles.len(), 1);
        assert_eq!(*styles.get(StyleId::DEFAULT), Style::default());
    }

    #[test]
    fn freed_ids_are_reused_lowest_first() {
        let mut styles = Styles::new();
        for n in 1..=3 {
            styles.intern(&colored(n));
        }
        styles.collect([StyleId(3)]);
        assert_eq!(styles.intern(&colored(4)), StyleId(1));
        assert_eq!(styles.intern(&colored(5)), StyleId(2));
        assert_eq!(styles.intern(&colored(6)), StyleId(4));
    }

    #[test]
    fn a_freed_style_interns_again() {
        let mut styles = Styles::new();
        styles.intern(&colored(1));
        let b = styles.intern(&colored(2));
        assert_eq!(b, StyleId(2));
        styles.collect([]);
        let again = styles.intern(&colored(2));
        assert_eq!(*styles.get(again), colored(2));
        assert_eq!(styles.len(), 2);
    }

    #[test]
    fn wants_collect_past_the_floor() {
        let mut styles = Styles::new();
        let mut ids = Vec::new();
        for n in 1..u32::try_from(COLLECT_FLOOR).unwrap_or(0) {
            ids.push(styles.intern(&colored(n)));
        }
        assert_eq!(styles.len(), COLLECT_FLOOR);
        assert!(!styles.wants_collect());
        ids.push(styles.intern(&colored(1 << 20)));
        assert!(styles.wants_collect());
        styles.collect(ids);
        assert!(!styles.wants_collect());
    }

    #[test]
    fn collect_truncates_trailing_free_slots() {
        let mut styles = Styles::new();
        for n in 1..=100 {
            styles.intern(&colored(n));
        }
        styles.collect([]);
        assert_eq!(styles.intern(&colored(7)), StyleId(1));
    }

    #[test]
    fn collect_ignores_ids_past_the_table() {
        let mut styles = Styles::new();
        let a = styles.intern(&colored(1));
        styles.collect([StyleId(900), a]);
        assert_eq!(styles.len(), 2);
    }
}
