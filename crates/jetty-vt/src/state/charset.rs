//! `Charsets`: the four designated character sets and which one is in GL.

/// A character set a screen can designate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Charset {
    /// US ASCII: characters print as themselves.
    #[default]
    Ascii,
    /// The DEC special graphics set (line drawing).
    DecSpecialGraphics,
}

/// The designations G0 to G3 and the index of the one invoked into GL.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Charsets {
    pub(crate) g: [Charset; 4],
    pub(crate) gl: u8,
}

impl Charsets {
    /// Whether GL holds ASCII, so characters print unchanged.
    pub(crate) fn is_ascii(self) -> bool {
        self.g
            .get(usize::from(self.gl))
            .is_none_or(|set| *set == Charset::Ascii)
    }

    /// The character to print for `c` through GL. Body: plan 02.
    #[expect(clippy::unused_self, reason = "body: plan 02")]
    pub(crate) fn translate(self, c: char) -> char {
        c
    }
}
