//! The pinned Unicode width table: how many columns a character takes.

use unicode_width::UnicodeWidthChar;

/// The Unicode version of the width table, fixed by the exact `unicode-width` dependency.
pub const UNICODE_VERSION: (u8, u8, u8) = unicode_width::UNICODE_VERSION;

/// The columns a printable character takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Width {
    /// Combining marks and format characters: no cell of their own.
    Zero,
    /// One column.
    Narrow,
    /// Two columns.
    Wide,
}

/// The width of `c`, or `None` for characters that never print (controls and C1 controls).
pub(crate) fn width(c: char) -> Option<Width> {
    match c.width()? {
        0 => Some(Width::Zero),
        1 => Some(Width::Narrow),
        _ => Some(Width::Wide),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_table_is_pinned() {
        assert_eq!(UNICODE_VERSION, (18, 0, 0));
        let expected = [
            ('a', Some(Width::Narrow)),
            ('中', Some(Width::Wide)),
            ('😀', Some(Width::Wide)),
            ('\u{301}', Some(Width::Zero)),
            ('\u{200B}', Some(Width::Zero)),
            ('\u{FE0F}', Some(Width::Zero)),
            ('\u{85}', None),
            ('\u{FFFD}', Some(Width::Narrow)),
            ('\u{E000}', Some(Width::Narrow)),
        ];
        for (c, width) in expected {
            assert_eq!(super::width(c), width, "U+{:04X}", u32::from(c));
        }
    }
}
