//! Helpers shared by the sequence tests.

use std::time::Instant;

use jetty_vt::{Config, DamageReport, Event, Size, Terminal};

pub fn terminal(cols: u16, rows: u16) -> Terminal {
    terminal_with(Config::new(Size::new(cols, rows)))
}

pub fn terminal_with(config: Config) -> Terminal {
    Terminal::new(config)
}

/// Feeds `bytes` at one instant and returns the events they produced.
pub fn feed(terminal: &mut Terminal, bytes: &[u8]) -> Vec<Event> {
    let mut events = Vec::new();
    terminal.feed(bytes, Instant::now(), &mut events);
    events
}

pub fn reply(text: &str) -> Event {
    Event::Reply(text.as_bytes().to_vec())
}

/// Feeds `bytes` at the instant `now`.
pub fn feed_at(terminal: &mut Terminal, bytes: &[u8], now: Instant) -> Vec<Event> {
    let mut events = Vec::new();
    terminal.feed(bytes, now, &mut events);
    events
}

/// Takes the pending damage now and returns the report with the damaged rows.
pub fn take(terminal: &mut Terminal) -> (DamageReport, Vec<u16>) {
    take_at(terminal, Instant::now())
}

/// Takes the pending damage at the instant `now` and returns the report with the damaged rows.
pub fn take_at(terminal: &mut Terminal, now: Instant) -> (DamageReport, Vec<u16>) {
    let mut rows = Vec::new();
    let report = terminal.take_damage(now, &mut rows);
    (report, rows)
}

/// The text of screen row `row`: each cell's character, with trailing spaces trimmed.
pub fn row_text(terminal: &Terminal, row: usize) -> String {
    let text: String = terminal.grid().rows()[row]
        .cells()
        .iter()
        .filter(|cell| !cell.is_spacer())
        .map(|cell| cell.ch())
        .collect();
    text.trim_end().to_string()
}
