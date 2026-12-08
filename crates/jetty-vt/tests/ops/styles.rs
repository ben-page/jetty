//! Style storage: the table stays bounded and reclaimed ids never change what a cell shows.

use jetty_vt::{Color, StyleId};

use crate::common::{feed, run, style};

/// The bytes selecting the truecolor foreground encoded in `n`, then one `X`.
fn paint(n: u32) -> Vec<u8> {
    let [_, r, g, b] = n.to_be_bytes();
    format!("\x1b[38;2;{r};{g};{b}mX").into_bytes()
}

fn rgb(n: u32) -> Color {
    let [_, r, g, b] = n.to_be_bytes();
    Color::Rgb(r, g, b)
}

#[test]
fn gradient_keeps_every_visible_color() {
    let mut terminal = run(100, 1, b"");
    let mut last = [0_u32; 100];
    for i in 0..200_000_u32 {
        let col = (i % 100) as usize;
        if col == 0 {
            feed(&mut terminal, b"\r");
        }
        feed(&mut terminal, &paint(i));
        last[col] = i;
    }
    for (col, &n) in last.iter().enumerate() {
        assert_eq!(style(&terminal, 0, col).fg, rgb(n), "column {col}");
    }
    assert!(terminal.styles().len() <= 2 * 65_536 + 2);
}

#[test]
fn scrollback_styles_survive_a_collection() {
    let mut terminal = run(10, 3, b"\x1b[38;2;1;2;3mA\x1b[m\r\n\r\n\r\n");
    for n in 0..70_000_u32 {
        feed(&mut terminal, b"\r");
        feed(&mut terminal, &paint(n + 1000));
    }
    let id = terminal
        .grid()
        .history()
        .get(0)
        .map(|row| row.cells()[0].style());
    let id = id.unwrap_or(StyleId::DEFAULT);
    assert_eq!(terminal.styles().get(id).fg, Color::Rgb(1, 2, 3));
}

#[test]
fn a_saved_pen_survives_a_collection() {
    let mut terminal = run(10, 1, b"\x1b[38;2;1;2;3m\x1b7\x1b[m");
    for n in 0..70_000_u32 {
        feed(&mut terminal, b"\r");
        feed(&mut terminal, &paint(n + 1000));
    }
    feed(&mut terminal, b"\x1b8\rX");
    assert_eq!(style(&terminal, 0, 0).fg, Color::Rgb(1, 2, 3));
}
