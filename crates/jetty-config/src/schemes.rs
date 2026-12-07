//! Named color schemes selectable with `[colors] scheme = "<name>"`.
//!
//! Sources: the Solarized values are Ethan Schoonover's palette
//! (<https://ethanschoonover.com/solarized/>); the gruvbox values are
//! morhetz/gruvbox (<https://github.com/morhetz/gruvbox>). `jetty-dark` is
//! Jetty's own default ([`ColorScheme::default`]).

use crate::settings::{ColorScheme, Rgb};

/// Every scheme name [`scheme`] accepts, in display order.
pub const SCHEME_NAMES: &[&str] = &[
    "jetty-dark",
    "solarized-dark",
    "solarized-light",
    "gruvbox-dark",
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
    let mut s = ColorScheme::default();
    match name {
        "jetty-dark" => {}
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

    #[test]
    fn every_scheme_has_16_distinct_slots_and_readable_fg() {
        for name in SCHEME_NAMES {
            let s = scheme(name).unwrap_or_else(|| panic!("{name} missing"));
            let distinct: HashSet<_> = s.palette.iter().collect();
            assert_eq!(distinct.len(), 16, "{name} palette repeats a color");
            assert_ne!(s.foreground, s.background, "{name} fg == bg");
        }
    }

    #[test]
    fn pinned_values() {
        let d = scheme("solarized-dark").unwrap();
        assert_eq!(d.background, Rgb(0x00, 0x2b, 0x36));
        let l = scheme("solarized-light").unwrap();
        assert_eq!(l.foreground, Rgb(0x65, 0x7b, 0x83));
        assert_eq!(l.palette, d.palette);
        let g = scheme("gruvbox-dark").unwrap();
        assert_eq!(g.selection, Rgb(0x50, 0x49, 0x45));
        assert_eq!(scheme("nope"), None);
    }
}
