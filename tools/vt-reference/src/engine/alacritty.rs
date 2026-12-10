//! Adapter for `alacritty_terminal`.

use vt_diff::engine::{Cell, Col, Engine, Output, Snap, attr};

use super::output::SharedOutput;

mod a {
    pub use alacritty_terminal::event::{Event, EventListener};
    pub use alacritty_terminal::grid::Dimensions;
    pub use alacritty_terminal::index::{Column, Line};
    pub use alacritty_terminal::term::cell::Flags;
    pub use alacritty_terminal::term::{Config, Term};
    pub use alacritty_terminal::vte::ansi::{Color, Processor};
}

struct ASize(usize, usize);
impl a::Dimensions for ASize {
    fn total_lines(&self) -> usize {
        self.1
    }
    fn screen_lines(&self) -> usize {
        self.1
    }
    fn columns(&self) -> usize {
        self.0
    }
}

/// Forwards the events the case format can express: replies, bell and title changes.
struct Listener(SharedOutput);

impl a::EventListener for Listener {
    fn send_event(&self, event: a::Event) {
        match event {
            a::Event::PtyWrite(text) => self.0.reply(text),
            a::Event::Bell => self.0.bell(),
            a::Event::Title(title) => self.0.title(&title),
            a::Event::ResetTitle => self.0.title_reset(),
            _ => {}
        }
    }
}

/// `alacritty_terminal` driven like the other engines.
pub struct Alacritty {
    term: a::Term<Listener>,
    parser: a::Processor,
    output: SharedOutput,
}

impl Alacritty {
    /// An engine of this size and scrollback.
    #[must_use]
    pub fn new(cols: usize, rows: usize, scrollback: usize) -> Self {
        let config = a::Config {
            scrolling_history: scrollback,
            ..a::Config::default()
        };
        let output = SharedOutput::default();
        Self {
            term: a::Term::new(config, &ASize(cols, rows), Listener(output.clone())),
            parser: a::Processor::new(),
            output,
        }
    }
}

#[allow(clippy::cast_possible_truncation)] // guarded by `< 16`
fn a_col(c: a::Color) -> Col {
    match c {
        a::Color::Named(n) if (n as usize) < 16 => Col::Indexed(n as u8),
        a::Color::Named(n) => Col::Named(format!("{n:?}")),
        a::Color::Indexed(i) => Col::Indexed(i),
        a::Color::Spec(rgb) => Col::Rgb(rgb.r, rgb.g, rgb.b),
    }
}

impl Engine for Alacritty {
    fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        self.term.resize(ASize(cols, rows));
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // grid sizes are far below i32::MAX
    fn snap(&self) -> Snap {
        use a::Dimensions as _;
        let grid = self.term.grid();
        let history = grid.history_size();
        let mut lines = Vec::new();
        for l in -(history as i32)..grid.screen_lines() as i32 {
            let row = &grid[a::Line(l)];
            let mut cells = Vec::with_capacity(grid.columns());
            for c in 0..grid.columns() {
                let cell = &row[a::Column(c)];
                let mut text = String::new();
                if !cell
                    .flags
                    .intersects(a::Flags::WIDE_CHAR_SPACER | a::Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    text.push(cell.c);
                    if let Some(z) = cell.zerowidth() {
                        text.extend(z);
                    }
                }
                let f = cell.flags;
                let mut attrs = 0;
                for (af, bit) in [
                    (a::Flags::BOLD, attr::BOLD),
                    (a::Flags::ITALIC, attr::ITALIC),
                    (a::Flags::UNDERLINE, attr::UNDERLINE),
                    (a::Flags::INVERSE, attr::INVERSE),
                    (a::Flags::DIM, attr::DIM),
                    (a::Flags::STRIKEOUT, attr::STRIKE),
                    (a::Flags::HIDDEN, attr::HIDDEN),
                    (a::Flags::DOUBLE_UNDERLINE, attr::DOUBLE_UNDERLINE),
                    (a::Flags::UNDERCURL, attr::UNDERCURL),
                    (a::Flags::WIDE_CHAR, attr::WIDE),
                    (
                        a::Flags::WIDE_CHAR_SPACER | a::Flags::LEADING_WIDE_CHAR_SPACER,
                        attr::SPACER,
                    ),
                    (a::Flags::WRAPLINE, attr::WRAP),
                ] {
                    if f.intersects(af) {
                        attrs |= bit;
                    }
                }
                cells.push(Cell {
                    text,
                    fg: a_col(cell.fg),
                    bg: a_col(cell.bg),
                    attrs,
                    ul: None,
                });
            }
            lines.push(cells);
        }
        let p = grid.cursor.point;
        Snap {
            history,
            lines,
            cursor: (p.line.0, p.column.0),
            pending_wrap: grid.cursor.input_needs_wrap,
        }
    }

    fn take_output(&mut self) -> Vec<Output> {
        self.output.take()
    }
}
