//! The helpers every integration test binary shares: build a terminal, feed it, read its rows.
//! Included with `#[path = "support/common.rs"] mod common;` (`#[path = "../support/common.rs"]` from a
//! directory binary).
#![allow(
    dead_code,
    reason = "each test binary uses some of the helpers and ignores the rest"
)]

use std::time::Instant;

use jetty_vt::{Config, Event, Row, Size, Terminal};

/// A terminal of `cols` by `rows` with the default configuration.
pub fn terminal(cols: u16, rows: u16) -> Terminal {
    Terminal::new(Config::new(Size::new(cols, rows)))
}

/// A terminal of `cols` by `rows` keeping `scrollback` rows of history.
pub fn terminal_with_scrollback(cols: u16, rows: u16, scrollback: usize) -> Terminal {
    let mut config = Config::new(Size::new(cols, rows));
    config.scrollback = scrollback;
    Terminal::new(config)
}

/// Feeds `bytes` at one instant and returns the events they produced.
pub fn feed(terminal: &mut Terminal, bytes: &[u8]) -> Vec<Event> {
    let mut events = Vec::new();
    terminal.feed(bytes, Instant::now(), &mut events);
    events
}

/// A terminal of `cols` by `rows` keeping `scrollback` rows of history, fed `input`.
pub fn fed(cols: u16, rows: u16, scrollback: usize, input: impl AsRef<[u8]>) -> Terminal {
    let mut terminal = terminal_with_scrollback(cols, rows, scrollback);
    feed(&mut terminal, input.as_ref());
    terminal
}

/// The text of `row`: each cell's character (spacers skipped), trailing spaces trimmed.
pub fn row_text(row: &Row) -> String {
    let text: String = row
        .cells()
        .iter()
        .filter(|cell| !cell.is_spacer())
        .map(|cell| cell.ch())
        .collect();
    text.trim_end().to_owned()
}

/// The text of screen row `row` of `terminal`, as `row_text` reads it.
pub fn screen_row_text(terminal: &Terminal, row: usize) -> String {
    row_text(&terminal.grid().rows()[row])
}
