//! A jetty-vt terminal as an engine-neutral snapshot.

use jetty_vt::{Attrs, Blink, CellKind, Color, Row, Style, Styles, Terminal, Underline};

use crate::engine::{Cell, Col, Snap, attr};

fn color(color: Color, default: &str) -> Col {
    match color {
        Color::Default => Col::Named(default.into()),
        Color::Indexed(i) => Col::Indexed(i),
        Color::Rgb(r, g, b) => Col::Rgb(r, g, b),
    }
}

/// The `attr` bits a style sets.
fn style_bits(style: &Style) -> u16 {
    let mut bits = 0;
    for (flag, bit) in [
        (Attrs::BOLD, attr::BOLD),
        (Attrs::FAINT, attr::DIM),
        (Attrs::ITALIC, attr::ITALIC),
        (Attrs::INVERSE, attr::INVERSE),
        (Attrs::HIDDEN, attr::HIDDEN),
        (Attrs::STRIKE, attr::STRIKE),
    ] {
        if style.attrs.contains(flag) {
            bits |= bit;
        }
    }
    bits |= match style.underline {
        Underline::None => 0,
        Underline::Single => attr::UNDERLINE,
        Underline::Double => attr::DOUBLE_UNDERLINE,
        Underline::Curly => attr::UNDERCURL,
        Underline::Dotted => attr::DOTTED_UNDERLINE,
        Underline::Dashed => attr::DASHED_UNDERLINE,
    };
    bits |= match style.blink {
        Blink::None => 0,
        Blink::Slow => attr::BLINK,
        Blink::Rapid => attr::RAPID_BLINK,
    };
    bits
}

/// One row's cells; the row's last cell carries `WRAP` when the row soft-wraps.
pub(super) fn cells(row: &Row, styles: &Styles) -> Vec<Cell> {
    let last = row.len().saturating_sub(1);
    row.cells()
        .iter()
        .enumerate()
        .map(|(col, cell)| {
            let style = styles.get(cell.style());
            let mut attrs = style_bits(style);
            match cell.kind() {
                CellKind::Wide => attrs |= attr::WIDE,
                _ if cell.is_spacer() => attrs |= attr::SPACER,
                _ => {}
            }
            if row.wraps() && col == last {
                attrs |= attr::WRAP;
            }
            let mut text = String::new();
            if !cell.is_spacer() {
                text.push(cell.ch());
                text.push_str(row.zero_width(col));
            }
            Cell {
                text,
                fg: color(style.fg, "Foreground"),
                bg: color(style.bg, "Background"),
                attrs,
                ul: Some(color(style.underline_color, "Foreground")),
            }
        })
        .collect()
}

/// History rows (oldest first), then the screen's rows.
pub(super) fn snap(term: &Terminal) -> Snap {
    let styles = term.styles();
    let grid = term.grid();
    let history = grid.history();
    let lines = history
        .iter()
        .chain(grid.rows())
        .map(|row| cells(row, styles))
        .collect();
    let cursor = term.cursor();
    Snap {
        history: history.len(),
        lines,
        cursor: (i32::from(cursor.row), usize::from(cursor.col)),
        pending_wrap: cursor.pending_wrap,
    }
}
