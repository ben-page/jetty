//! `Cell`: one screen position packed into eight bytes.

use super::StyleId;

const CHAR_MASK: u32 = 0x1F_FFFF;
const KIND_SHIFT: u32 = 21;
const KIND_MASK: u32 = 0b11 << KIND_SHIFT;
const PROTECTED: u32 = 1 << 23;
const EXTRAS: u32 = 1 << 24;
const TAB_START: u32 = 1 << 25;

/// How a cell takes part in a wide character.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CellKind {
    /// An ordinary one-column cell.
    #[default]
    Narrow,
    /// The first of the two cells of a wide character.
    Wide,
    /// The second cell of a wide character; it holds no text of its own.
    Spacer,
    /// A spacer left at the end of a row when a wide character wrapped to the next.
    LeadingSpacer,
}

impl CellKind {
    const fn bits(self) -> u32 {
        (self as u32) << KIND_SHIFT
    }

    const fn from_bits(word: u32) -> Self {
        match (word & KIND_MASK) >> KIND_SHIFT {
            0 => Self::Narrow,
            1 => Self::Wide,
            2 => Self::Spacer,
            _ => Self::LeadingSpacer,
        }
    }
}

/// One screen position: a character, its style and a few flags, in eight bytes.
///
/// The character takes bits 0-20 of the word, the [`CellKind`] bits 21-22, then flags for protected (DECSCA), zero-width
/// marks held by the row, and tab start. Soft wrap is a row property, not a cell flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    word: u32,
    style: StyleId,
}

impl Cell {
    /// A default-styled narrow space.
    pub(crate) const BLANK: Self = Self::new(' ', StyleId::DEFAULT);

    /// A narrow, unflagged cell. Any write goes through here, so it clears the tab-start bit.
    pub(crate) const fn new(ch: char, style: StyleId) -> Self {
        Self {
            word: ch as u32,
            style,
        }
    }

    /// The cell's character; an empty cell is a space.
    #[must_use]
    pub fn ch(self) -> char {
        char::from_u32(self.word & CHAR_MASK).unwrap_or(' ')
    }

    /// The cell's style.
    #[must_use]
    pub fn style(self) -> StyleId {
        self.style
    }

    /// How the cell takes part in a wide character.
    #[must_use]
    pub fn kind(self) -> CellKind {
        CellKind::from_bits(self.word)
    }

    /// Whether the cell is the second half of a wide character or a leading spacer.
    #[must_use]
    pub fn is_spacer(self) -> bool {
        matches!(self.kind(), CellKind::Spacer | CellKind::LeadingSpacer)
    }

    /// Whether selective erase must spare the cell (DECSCA).
    #[must_use]
    pub fn is_protected(self) -> bool {
        self.word & PROTECTED != 0
    }

    /// Whether the row holds zero-width marks for the cell.
    #[must_use]
    pub fn has_extras(self) -> bool {
        self.word & EXTRAS != 0
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by plan 02"))]
    /// Whether horizontal tab produced the cell, so text extraction can restore the tab.
    pub(crate) fn is_tab_start(self) -> bool {
        self.word & TAB_START != 0
    }

    fn with_flag(self, flag: u32, on: bool) -> Self {
        let word = if on {
            self.word | flag
        } else {
            self.word & !flag
        };
        Self { word, ..self }
    }

    #[must_use]
    pub(crate) fn with_kind(self, kind: CellKind) -> Self {
        Self {
            word: self.word & !KIND_MASK | kind.bits(),
            ..self
        }
    }

    #[must_use]
    pub(crate) fn with_extras(self, on: bool) -> Self {
        self.with_flag(EXTRAS, on)
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by plan 02"))]
    #[must_use]
    pub(crate) fn with_protected(self, on: bool) -> Self {
        self.with_flag(PROTECTED, on)
    }

    #[must_use]
    pub(crate) fn with_tab_start(self, on: bool) -> Self {
        self.with_flag(TAB_START, on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_is_eight_bytes() {
        assert_eq!(std::mem::size_of::<Cell>(), 8);
    }

    #[test]
    fn cell_round_trips_char_style_kind_and_bits() {
        let kinds = [
            CellKind::Narrow,
            CellKind::Wide,
            CellKind::Spacer,
            CellKind::LeadingSpacer,
        ];
        for ch in ['a', '中', '\u{10FFFF}', ' '] {
            for kind in kinds {
                let style = StyleId(u32::MAX);
                let plain = Cell::new(ch, style).with_kind(kind);
                assert_eq!((plain.ch(), plain.style(), plain.kind()), (ch, style, kind));
                assert!(!plain.has_extras() && !plain.is_protected() && !plain.is_tab_start());

                let flagged = plain
                    .with_extras(true)
                    .with_protected(true)
                    .with_tab_start(true);
                assert_eq!(
                    (flagged.ch(), flagged.style(), flagged.kind()),
                    (ch, style, kind)
                );
                assert!(flagged.has_extras() && flagged.is_protected() && flagged.is_tab_start());
                assert_eq!(
                    flagged.is_spacer(),
                    matches!(kind, CellKind::Spacer | CellKind::LeadingSpacer)
                );

                let cleared = flagged
                    .with_extras(false)
                    .with_protected(false)
                    .with_tab_start(false);
                assert_eq!(cleared, plain);
            }
        }
    }

    #[test]
    fn blank_is_a_default_narrow_space() {
        assert_eq!(
            (Cell::BLANK.ch(), Cell::BLANK.style(), Cell::BLANK.kind()),
            (' ', StyleId::DEFAULT, CellKind::Narrow)
        );
    }
}
