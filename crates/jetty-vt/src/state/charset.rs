//! `Charsets`: the two designated character sets (G0 and G1) and which one is in GL.

/// A character set a screen can designate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Charset {
    /// US ASCII: characters print as themselves.
    #[default]
    Ascii,
    /// The DEC special graphics set (line drawing).
    DecSpecialGraphics,
}

/// The designations G0 and G1 and the index of the one invoked into GL. G2 and G3 are not kept: nothing invokes them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Charsets {
    pub(crate) g: [Charset; 2],
    pub(crate) gl: u8,
}

/// DEC Special Graphics for 0x5F..=0x7E, in order.
const SPECIAL_GRAPHICS: [char; 32] = [
    ' ', '\u{25C6}', '\u{2592}', '\u{2409}', '\u{240C}', '\u{240D}', '\u{240A}', '\u{00B0}',
    '\u{00B1}', '\u{2424}', '\u{240B}', '\u{2518}', '\u{2510}', '\u{250C}', '\u{2514}', '\u{253C}',
    '\u{23BA}', '\u{23BB}', '\u{2500}', '\u{23BC}', '\u{23BD}', '\u{251C}', '\u{2524}', '\u{2534}',
    '\u{252C}', '\u{2502}', '\u{2264}', '\u{2265}', '\u{03C0}', '\u{2260}', '\u{00A3}', '\u{00B7}',
];

impl Charsets {
    /// Whether GL holds ASCII, so characters print unchanged.
    pub(crate) fn is_ascii(self) -> bool {
        self.g
            .get(usize::from(self.gl))
            .is_none_or(|set| *set == Charset::Ascii)
    }

    /// The character to print for `c` through GL.
    pub(crate) fn translate(self, c: char) -> char {
        if self.is_ascii() {
            return c;
        }
        u32::from(c)
            .checked_sub(0x5F)
            .and_then(|index| SPECIAL_GRAPHICS.get(usize::try_from(index).ok()?))
            .copied()
            .unwrap_or(c)
    }

    /// Designates `set` as G`slot`; a slot past G1 is ignored.
    pub(crate) fn designate(&mut self, slot: usize, set: Charset) {
        if let Some(entry) = self.g.get_mut(slot) {
            *entry = set;
        }
    }

    /// Invokes G`slot` into GL: 0 for SI, 1 for SO.
    pub(crate) fn invoke_into_gl(&mut self, slot: u8) {
        self.gl = slot;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_translates_to_itself() {
        let charsets = Charsets::default();
        assert!(charsets.is_ascii());
        assert_eq!(charsets.translate('q'), 'q');
    }

    #[test]
    fn dec_special_graphics_table() {
        let mut charsets = Charsets::default();
        charsets.designate(0, Charset::DecSpecialGraphics);
        for (from, to) in [
            ('_', ' '),
            ('`', '\u{25C6}'),
            ('a', '\u{2592}'),
            ('j', '\u{2518}'),
            ('k', '\u{2510}'),
            ('l', '\u{250C}'),
            ('m', '\u{2514}'),
            ('n', '\u{253C}'),
            ('q', '\u{2500}'),
            ('t', '\u{251C}'),
            ('u', '\u{2524}'),
            ('v', '\u{2534}'),
            ('w', '\u{252C}'),
            ('x', '\u{2502}'),
            ('~', '\u{00B7}'),
            ('A', 'A'),
            ('^', '^'),
            ('\u{4E2D}', '\u{4E2D}'),
        ] {
            assert_eq!(charsets.translate(from), to, "{from:?}");
        }
    }

    #[test]
    fn gl_selects_the_set() {
        let mut charsets = Charsets::default();
        charsets.designate(1, Charset::DecSpecialGraphics);
        assert!(charsets.is_ascii());
        charsets.invoke_into_gl(1);
        assert!(!charsets.is_ascii());
        assert_eq!(charsets.translate('q'), '\u{2500}');
        charsets.invoke_into_gl(0);
        assert_eq!(charsets.translate('q'), 'q');
    }
}
