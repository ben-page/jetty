//! Named color schemes selectable with `[colors] scheme = "<name>"`.
//!
//! Sources: the Solarized values are Ethan Schoonover's palette
//! (<https://ethanschoonover.com/solarized/>); the gruvbox values are
//! morhetz/gruvbox (<https://github.com/morhetz/gruvbox>); the Crisp values are
//! from <https://github.com/ben-page/zellij-theme-crisp> (CC0). `crisp-dark`
//! is the default ([`ColorScheme::default`]); `jetty-dark` is Jetty's v0 look.

use crate::schema::settings::{ColorScheme, Rgb};

/// Every scheme name [`scheme`] accepts, in display order.
pub const SCHEME_NAMES: &[&str] = &[
    "crisp-dark",
    "crisp-light",
    "jetty-dark",
    "solarized-dark",
    "solarized-light",
    "gruvbox-dark",
];

/// The Crisp dark scheme's sixteen ANSI colors: the default scheme's palette
/// ([`ColorScheme::default`]).
pub(crate) const CRISP_DARK_PALETTE: [Rgb; 16] = [
    Rgb(0x33, 0x35, 0x3a),
    Rgb(0xfe, 0x6f, 0x63),
    Rgb(0x83, 0xca, 0x40),
    Rgb(0xda, 0xb0, 0x5e),
    Rgb(0x44, 0xae, 0xfe),
    Rgb(0xba, 0x81, 0xe7),
    Rgb(0x3d, 0xbb, 0xca),
    Rgb(0xda, 0xda, 0xda),
    Rgb(0x8b, 0x8d, 0x96),
    Rgb(0xfe, 0x95, 0x8a),
    Rgb(0xa0, 0xda, 0x6f),
    Rgb(0xec, 0xcc, 0x8d),
    Rgb(0x7d, 0xc3, 0xfe),
    Rgb(0xcd, 0xa3, 0xef),
    Rgb(0x7d, 0xd1, 0xdb),
    Rgb(0xf2, 0xf1, 0xec),
];

/// The sixteen ANSI colors Solarized uses for both its dark and light variants.
const SOLARIZED_PALETTE: [Rgb; 16] = [
    Rgb(0x07, 0x36, 0x42),
    Rgb(0xdc, 0x32, 0x2f),
    Rgb(0x85, 0x99, 0x00),
    Rgb(0xb5, 0x89, 0x00),
    Rgb(0x26, 0x8b, 0xd2),
    Rgb(0xd3, 0x36, 0x82),
    Rgb(0x2a, 0xa1, 0x98),
    Rgb(0xee, 0xe8, 0xd5),
    Rgb(0x00, 0x2b, 0x36),
    Rgb(0xcb, 0x4b, 0x16),
    Rgb(0x58, 0x6e, 0x75),
    Rgb(0x65, 0x7b, 0x83),
    Rgb(0x83, 0x94, 0x96),
    Rgb(0x6c, 0x71, 0xc4),
    Rgb(0x93, 0xa1, 0xa1),
    Rgb(0xfd, 0xf6, 0xe3),
];

/// The Crisp light scheme's sixteen ANSI colors.
const CRISP_LIGHT_PALETTE: [Rgb; 16] = [
    Rgb(0x1c, 0x1e, 0x22),
    Rgb(0xac, 0x22, 0x20),
    Rgb(0x1d, 0x67, 0x17),
    Rgb(0x70, 0x54, 0x19),
    Rgb(0x16, 0x54, 0xb7),
    Rgb(0x85, 0x26, 0xbd),
    Rgb(0x1b, 0x62, 0x6b),
    Rgb(0xc4, 0xc3, 0xbd),
    Rgb(0x4e, 0x51, 0x57),
    Rgb(0xc0, 0x28, 0x26),
    Rgb(0x23, 0x74, 0x1c),
    Rgb(0x80, 0x60, 0x1d),
    Rgb(0x1b, 0x5f, 0xcd),
    Rgb(0x96, 0x2b, 0xd5),
    Rgb(0x21, 0x6e, 0x78),
    Rgb(0xff, 0xff, 0xff),
];

/// Jetty's v0 spike palette.
const JETTY_DARK_PALETTE: [Rgb; 16] = [
    Rgb(0x1d, 0x1f, 0x21),
    Rgb(0xcc, 0x66, 0x66),
    Rgb(0xb5, 0xbd, 0x68),
    Rgb(0xf0, 0xc6, 0x74),
    Rgb(0x81, 0xa2, 0xbe),
    Rgb(0xb2, 0x94, 0xbb),
    Rgb(0x8a, 0xbe, 0xb7),
    Rgb(0xc5, 0xc8, 0xc6),
    Rgb(0x66, 0x66, 0x66),
    Rgb(0xd5, 0x4e, 0x53),
    Rgb(0xb9, 0xca, 0x4a),
    Rgb(0xe7, 0xc5, 0x47),
    Rgb(0x7a, 0xa6, 0xda),
    Rgb(0xc3, 0x97, 0xd8),
    Rgb(0x70, 0xc0, 0xb1),
    Rgb(0xea, 0xea, 0xea),
];

const GRUVBOX_PALETTE: [Rgb; 16] = [
    Rgb(0x28, 0x28, 0x28),
    Rgb(0xcc, 0x24, 0x1d),
    Rgb(0x98, 0x97, 0x1a),
    Rgb(0xd7, 0x99, 0x21),
    Rgb(0x45, 0x85, 0x88),
    Rgb(0xb1, 0x62, 0x86),
    Rgb(0x68, 0x9d, 0x6a),
    Rgb(0xa8, 0x99, 0x84),
    Rgb(0x92, 0x83, 0x74),
    Rgb(0xfb, 0x49, 0x34),
    Rgb(0xb8, 0xbb, 0x26),
    Rgb(0xfa, 0xbd, 0x2f),
    Rgb(0x83, 0xa5, 0x98),
    Rgb(0xd3, 0x86, 0x9b),
    Rgb(0x8e, 0xc0, 0x7c),
    Rgb(0xeb, 0xdb, 0xb2),
];

/// Returns the scheme called `name`, or `None` if it is not in [`SCHEME_NAMES`].
#[must_use]
pub fn scheme(name: &str) -> Option<ColorScheme> {
    let name = *SCHEME_NAMES.iter().find(|n| **n == name)?;
    let mut s = ColorScheme {
        name,
        ..ColorScheme::default()
    };
    match name {
        "crisp-dark" => {}
        "crisp-light" => {
            s.foreground = Rgb(0x1c, 0x1e, 0x22);
            s.background = Rgb(0xee, 0xee, 0xeb);
            s.cursor = Rgb(0x1c, 0x1e, 0x22);
            s.selection = Rgb(0xbf, 0xd4, 0xe7);
            s.palette = CRISP_LIGHT_PALETTE;
        }
        "jetty-dark" => {
            s.foreground = Rgb(0xd8, 0xd8, 0xd8);
            s.background = Rgb(0x18, 0x18, 0x18);
            s.cursor = Rgb(0xd8, 0xd8, 0xd8);
            s.selection = Rgb(0x37, 0x3b, 0x41);
            s.palette = JETTY_DARK_PALETTE;
        }
        "solarized-dark" => {
            s.foreground = Rgb(0x83, 0x94, 0x96);
            s.background = Rgb(0x00, 0x2b, 0x36);
            s.cursor = Rgb(0x93, 0xa1, 0xa1);
            s.selection = Rgb(0x07, 0x36, 0x42);
            s.palette = SOLARIZED_PALETTE;
        }
        "solarized-light" => {
            s.foreground = Rgb(0x65, 0x7b, 0x83);
            s.background = Rgb(0xfd, 0xf6, 0xe3);
            s.cursor = Rgb(0x58, 0x6e, 0x75);
            s.selection = Rgb(0xee, 0xe8, 0xd5);
            s.palette = SOLARIZED_PALETTE;
        }
        "gruvbox-dark" => {
            s.foreground = Rgb(0xeb, 0xdb, 0xb2);
            s.background = Rgb(0x28, 0x28, 0x28);
            s.cursor = Rgb(0xeb, 0xdb, 0xb2);
            s.selection = Rgb(0x50, 0x49, 0x45);
            s.palette = GRUVBOX_PALETTE;
        }
        _ => return None,
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// "Readable" here means the foreground differs from the background.
    #[test]
    fn every_scheme_has_16_distinct_slots_and_readable_fg() {
        for name in SCHEME_NAMES {
            let s = scheme(name).unwrap_or_else(|| panic!("{name} missing"));
            let distinct: HashSet<_> = s.palette.iter().collect();
            assert_eq!(distinct.len(), 16, "{name} palette repeats a color");
            assert_ne!(s.foreground, s.background, "{name} fg == bg");
        }
    }

    /// Parses `#rrggbb` text.
    fn h(text: &str) -> Rgb {
        Rgb::parse(text).unwrap()
    }

    fn pal(text: &str) -> [Rgb; 16] {
        let v: Vec<Rgb> = text.split_whitespace().map(h).collect();
        v.try_into().unwrap()
    }

    // The hex strings below come from the sources the module doc names, not from the tables.
    const SOLARIZED_PAL: &str = "#073642 #dc322f #859900 #b58900 #268bd2 #d33682 #2aa198 #eee8d5 #002b36 #cb4b16 #586e75 #657b83 #839496 #6c71c4 #93a1a1 #fdf6e3";
    const GRUVBOX_PAL: &str = "#282828 #cc241d #98971a #d79921 #458588 #b16286 #689d6a #a89984 #928374 #fb4934 #b8bb26 #fabd2f #83a598 #d3869b #8ec07c #ebdbb2";

    const CRISP_DARK_PAL: &str = "#33353a #fe6f63 #83ca40 #dab05e #44aefe #ba81e7 #3dbbca #dadada #8b8d96 #fe958a #a0da6f #eccc8d #7dc3fe #cda3ef #7dd1db #f2f1ec";
    const CRISP_LIGHT_PAL: &str = "#1c1e22 #ac2220 #1d6717 #705419 #1654b7 #8526bd #1b626b #c4c3bd #4e5157 #c02826 #23741c #80601d #1b5fcd #962bd5 #216e78 #ffffff";

    #[test]
    fn crisp_values_are_pinned() {
        let d = scheme("crisp-dark").unwrap();
        assert_eq!(
            (d.foreground, d.background, d.cursor, d.selection),
            (h("#dadada"), h("#1b1c1f"), h("#dadada"), h("#213546"))
        );
        assert_eq!(d.palette, pal(CRISP_DARK_PAL));
        let l = scheme("crisp-light").unwrap();
        assert_eq!(
            (l.foreground, l.background, l.cursor, l.selection),
            (h("#1c1e22"), h("#eeeeeb"), h("#1c1e22"), h("#bfd4e7"))
        );
        assert_eq!(l.palette, pal(CRISP_LIGHT_PAL));
    }

    #[test]
    fn jetty_dark_keeps_its_v0_values() {
        let j = scheme("jetty-dark").unwrap();
        assert_eq!((j.foreground, j.background), (h("#d8d8d8"), h("#181818")));
        assert_eq!((j.cursor, j.selection), (h("#d8d8d8"), h("#373b41")));
        assert_eq!(j.palette[0], h("#1d1f21"));
        assert_eq!(j.palette[15], h("#eaeaea"));
    }

    #[test]
    fn pinned_values() {
        let cases = [
            (
                "solarized-dark",
                "#839496",
                "#002b36",
                "#93a1a1",
                "#073642",
                SOLARIZED_PAL,
            ),
            (
                "solarized-light",
                "#657b83",
                "#fdf6e3",
                "#586e75",
                "#eee8d5",
                SOLARIZED_PAL,
            ),
            (
                "gruvbox-dark",
                "#ebdbb2",
                "#282828",
                "#ebdbb2",
                "#504945",
                GRUVBOX_PAL,
            ),
        ];
        for (name, fg, bg, cursor, sel, palette) in cases {
            let s = scheme(name).unwrap();
            assert_eq!(s.foreground, h(fg), "{name} foreground");
            assert_eq!(s.background, h(bg), "{name} background");
            assert_eq!(s.cursor, h(cursor), "{name} cursor");
            assert_eq!(s.selection, h(sel), "{name} selection");
            assert_eq!(s.palette, pal(palette), "{name} palette");
        }
        assert_eq!(scheme("nope"), None);
    }
}
