//! Adapter for `rio-vt`.

use vt_diff::engine::{Cell, Col, Engine, Output, Snap, attr};

use super::output::SharedOutput;

mod r {
    pub use rio_vt::ansi::CursorShape;
    pub use rio_vt::config::colors::AnsiColor;
    pub use rio_vt::crosswords::grid::Dimensions;
    pub use rio_vt::crosswords::pos::{Column, Line};
    pub use rio_vt::crosswords::square::Wide;
    pub use rio_vt::crosswords::style::StyleFlags;
    pub use rio_vt::crosswords::{Crosswords, CrosswordsSize};
    pub use rio_vt::event::{EventListener, RioEvent, WindowId};
    pub use rio_vt::performer::handler::Processor;
}

/// Forwards the events the case format can express: replies, bell and title changes.
struct Listener(SharedOutput);

impl r::EventListener for Listener {
    fn send_event(&self, event: r::RioEvent, _id: r::WindowId) {
        match event {
            r::RioEvent::PtyWrite(_, text) => self.0.reply(text),
            r::RioEvent::Bell(_) => self.0.bell(),
            r::RioEvent::Title(_, title) => self.0.title(&title),
            r::RioEvent::ResetTitle => self.0.title_reset(),
            _ => {}
        }
    }
}

/// `rio-vt` driven like the other engines.
pub struct Rio {
    term: r::Crosswords<Listener>,
    parser: r::Processor,
    output: SharedOutput,
}

impl Rio {
    /// An engine of this size and scrollback.
    #[must_use]
    pub fn new(cols: usize, rows: usize, scrollback: usize) -> Self {
        let size = r::CrosswordsSize::new(cols, rows);
        let output = SharedOutput::default();
        let mut term = r::Crosswords::new(
            size,
            r::CursorShape::Block,
            Listener(output.clone()),
            r::WindowId::from(0),
            0,
            scrollback,
        );
        // Like for like: alacritty has no mode 2027; rio defaults it on. The corpus turns it on explicitly.
        term.set_grapheme_clustering(false);
        Self {
            term,
            parser: r::Processor::default(),
            output,
        }
    }
}

#[allow(clippy::cast_possible_truncation)] // guarded by `< 16`
fn r_col(c: r::AnsiColor) -> Col {
    match c {
        r::AnsiColor::Named(n) if (n as usize) < 16 => Col::Indexed(n as u8),
        r::AnsiColor::Named(n) => Col::Named(format!("{n:?}")),
        r::AnsiColor::Indexed(i) => Col::Indexed(i),
        r::AnsiColor::Spec(rgb) => Col::Rgb(rgb.r, rgb.g, rgb.b),
    }
}

impl Engine for Rio {
    fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        self.term.resize(r::CrosswordsSize::new(cols, rows));
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // grid sizes are far below i32::MAX
    fn snap(&self) -> Snap {
        use r::Dimensions as _;
        let grid = &self.term.grid;
        let history = grid.history_size();
        let mut lines = Vec::new();
        for l in -(history as i32)..grid.screen_lines() as i32 {
            let row = &grid[r::Line(l)];
            let mut cells = Vec::with_capacity(grid.columns());
            for c in 0..grid.columns() {
                let sq = row[r::Column(c)];
                let wide = sq.wide();
                let spacer = !matches!(wide, r::Wide::Narrow | r::Wide::Wide);
                let mut text = String::new();
                if !spacer {
                    // rio stores an empty cell as NUL; alacritty as a space.
                    text.push(if sq.c() == '\0' { ' ' } else { sq.c() });
                    // Checked: a background-only cell keeps its blue channel in the extras-id bits.
                    if let Some(e) = sq
                        .extras_id_checked()
                        .and_then(|id| grid.extras_table.get(id))
                    {
                        text.extend(e.zerowidth.iter());
                    }
                }
                let style = grid.style_of(&sq);
                let f = style.flags;
                let mut attrs = 0;
                for (rf, bit) in [
                    (r::StyleFlags::BOLD, attr::BOLD),
                    (r::StyleFlags::ITALIC, attr::ITALIC),
                    (r::StyleFlags::UNDERLINE, attr::UNDERLINE),
                    (r::StyleFlags::INVERSE, attr::INVERSE),
                    (r::StyleFlags::DIM, attr::DIM),
                    (r::StyleFlags::STRIKEOUT, attr::STRIKE),
                    (r::StyleFlags::HIDDEN, attr::HIDDEN),
                    (r::StyleFlags::DOUBLE_UNDERLINE, attr::DOUBLE_UNDERLINE),
                    (r::StyleFlags::UNDERCURL, attr::UNDERCURL),
                ] {
                    if f.intersects(rf) {
                        attrs |= bit;
                    }
                }
                if matches!(wide, r::Wide::Wide) {
                    attrs |= attr::WIDE;
                }
                if spacer {
                    attrs |= attr::SPACER;
                }
                if sq.wrapline() {
                    attrs |= attr::WRAP;
                }
                cells.push(Cell {
                    text,
                    fg: r_col(style.fg),
                    bg: r_col(style.bg),
                    attrs,
                    ul: None,
                });
            }
            lines.push(cells);
        }
        let p = grid.cursor.pos;
        Snap {
            history,
            lines,
            cursor: (p.row.0, p.col.0),
            pending_wrap: grid.cursor.should_wrap,
        }
    }

    fn take_output(&mut self) -> Vec<Output> {
        self.output.take()
    }
}
