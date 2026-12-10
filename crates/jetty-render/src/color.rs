//! Pure color resolution: protocol [`Color`]s and [`Style`] flags to concrete RGB.
//!
//! Choices (documented per the task):
//! - `Default` fg/bg map to the scheme foreground/background; `Indexed(0..16)` to the scheme
//!   palette; 16..232 to the xterm 6x6x6 cube (component levels 0, 95, 135, 175, 215, 255);
//!   232..256 to the grayscale ramp `8 + 10 * n`.
//! - `INVERSE` swaps the resolved fg and bg.
//! - `DIM` moves fg toward bg: `fg' = bg + (fg - bg) * 2/3` ([`DIM_NUM`]/[`DIM_DEN`]).
//! - `BOLD` does **not** brighten indexed colors 0-7; bold is a font weight only (as in
//!   Alacritty's default). Applications that want bright colors send 90-97 / indexed 8-15.

use jetty_config::{ColorScheme, Rgb};
use jetty_protocol::{Color, Style, flags};

/// Dim keeps this fraction (numerator over [`DIM_DEN`]) of the fg-to-bg distance.
pub const DIM_NUM: u32 = 2;
/// Denominator of the dim fraction.
pub const DIM_DEN: u32 = 3;

/// A [`ColorScheme`] snapshot used to resolve cell colors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Default foreground.
    pub foreground: Rgb,
    /// Default background.
    pub background: Rgb,
    /// Cursor color.
    pub cursor: Rgb,
    /// Selection tint color.
    pub selection: Rgb,
    ansi: [Rgb; 16],
}

/// Linear blend `a + (b - a) * num / den` per channel.
#[must_use]
pub fn mix(a: Rgb, b: Rgb, num: u32, den: u32) -> Rgb {
    let m = |x: u8, y: u8| {
        let (x, y) = (i64::from(x), i64::from(y));
        let v = x + (y - x) * i64::from(num) / i64::from(den);
        u8::try_from(v.clamp(0, 255)).unwrap_or(255)
    };
    Rgb(m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

impl Palette {
    /// Builds a palette from the configured scheme.
    #[must_use]
    pub fn new(s: &ColorScheme) -> Self {
        Self {
            foreground: s.foreground,
            background: s.background,
            cursor: s.cursor,
            selection: s.selection,
            ansi: s.palette,
        }
    }

    /// The search highlights' tint: the scheme's bright yellow (`ansi[11]`).
    #[must_use]
    pub fn search_tint(&self) -> Rgb {
        self.ansi[11]
    }

    /// Resolves one color; `fg` selects which default `Color::Default` means.
    #[must_use]
    pub fn color(&self, c: Color, fg: bool) -> Rgb {
        match c {
            Color::Indexed(i) => self.indexed(i),
            Color::Rgb(r, g, b) => Rgb(r, g, b),
            _ if fg => self.foreground,
            _ => self.background,
        }
    }

    fn indexed(&self, i: u8) -> Rgb {
        match i {
            0..=15 => self.ansi[usize::from(i)],
            16..=231 => {
                let n = i - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
                Rgb(level(n / 36), level((n / 6) % 6), level(n % 6))
            }
            232..=255 => {
                let v = 8 + 10 * (i - 232);
                Rgb(v, v, v)
            }
        }
    }

    /// Resolves a style to `(fg, bg)` after `INVERSE` and `DIM`.
    #[must_use]
    pub fn resolve(&self, s: &Style) -> (Rgb, Rgb) {
        let mut fg = self.color(s.fg, true);
        let mut bg = self.color(s.bg, false);
        if s.flags & flags::INVERSE != 0 {
            std::mem::swap(&mut fg, &mut bg);
        }
        if s.flags & flags::DIM != 0 {
            fg = mix(bg, fg, DIM_NUM, DIM_DEN);
        }
        (fg, bg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_protocol::flags;
    #[test]
    fn color_resolution_indexed_and_default() {
        let mut sc = ColorScheme::default();
        sc.foreground = Rgb(10, 20, 30);
        sc.background = Rgb(1, 2, 3);
        sc.palette[1] = Rgb(200, 0, 0);
        let p = Palette::new(&sc);
        assert_eq!(p.color(Color::Default, true), Rgb(10, 20, 30));
        assert_eq!(p.color(Color::Default, false), Rgb(1, 2, 3));
        assert_eq!(p.color(Color::Indexed(1), true), Rgb(200, 0, 0));
        assert_eq!(p.color(Color::Indexed(16), true), Rgb(0, 0, 0));
        assert_eq!(p.color(Color::Indexed(21), true), Rgb(0, 0, 255));
        assert_eq!(p.color(Color::Indexed(231), true), Rgb(255, 255, 255));
        assert_eq!(p.color(Color::Indexed(232), true), Rgb(8, 8, 8));
        assert_eq!(p.color(Color::Indexed(255), true), Rgb(238, 238, 238));
        assert_eq!(p.color(Color::Rgb(5, 6, 7), true), Rgb(5, 6, 7));
        let mut st = Style::default();
        st.flags = flags::INVERSE;
        assert_eq!(p.resolve(&st), (Rgb(1, 2, 3), Rgb(10, 20, 30)));
    }
}
