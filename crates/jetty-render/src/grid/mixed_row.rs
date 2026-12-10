//! A row of mixed cells, shared by `grid`'s unit tests and the CPU bench
//! (`benches/build_row.rs`, which pulls this file in with `#[path]`). It names only
//! `jetty_protocol` items, so it builds in both.

use jetty_protocol::{Color, DecodedCell, Style, flags};

/// A cell holding `text` in `fg` on `bg` with `flags`.
pub(crate) fn styled(text: &str, fg: Color, bg: Color, flags: u16) -> DecodedCell {
    let mut style = Style::default();
    style.fg = fg;
    style.bg = bg;
    style.flags = flags;
    DecodedCell {
        text: text.to_owned(),
        style,
        wide_spacer: false,
    }
}

/// Letters, an arrow, underline, italic, strike, box drawing, a colored blank, a hidden
/// cell, a wide cell and its spacer, and punctuation at the end.
pub(crate) fn mixed_row() -> Vec<DecodedCell> {
    let d = Color::Default;
    let mut spacer = styled("", d, d, 0);
    spacer.wide_spacer = true;
    vec![
        styled("a", Color::Indexed(1), d, flags::BOLD),
        styled("-", d, d, 0),
        styled(">", d, d, 0),
        styled("b", d, d, flags::UNDERLINE),
        styled("=", d, d, flags::ITALIC),
        styled("=", d, d, flags::STRIKE),
        styled("\u{2500}", d, d, 0),
        styled(" ", d, Color::Rgb(0, 0, 200), 0),
        styled("x", d, d, flags::HIDDEN),
        styled("W", d, d, flags::WIDE),
        spacer,
        styled("!", d, d, 0),
    ]
}
