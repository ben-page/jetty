//! Adapter for `jetty-vt`, the engine under development.

mod events;
mod query;
mod snap;

use std::collections::BTreeMap;
use std::time::Instant;

use jetty_vt::{Config, Event, Keypad, Point, Position, ReplyKinds, Size, Terminal};

use super::{DamageSnap, Engine, EngineState, Output, Snap, ViewportSnap, row_text};
use crate::SCROLLBACK;
use crate::conformance::EngineUnderTest;
use crate::spec::{
    ModeName, PositionExpect, Query, QueryResult, SpecCase, SpecStep, ViewportScroll,
    cursor_shape_name, modify_other_keys_level,
};

/// Rows a text or search query may scan per call before it is called again.
const QUERY_BUDGET: usize = 64;

/// The jetty-vt engine driven like the others, with the host-facing calls the case format needs.
pub struct JettyVt {
    term: Terminal,
    events: Vec<Event>,
    now: Instant,
    marks: BTreeMap<String, Position>,
}

fn size(cols: usize, rows: usize) -> Size {
    let clamp = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
    Size::new(clamp(cols), clamp(rows))
}

impl JettyVt {
    /// An engine of this size and scrollback, with the default reply policy and features.
    #[must_use]
    pub fn new(cols: usize, rows: usize, scrollback: usize) -> Self {
        let mut config = Config::new(size(cols, rows));
        config.scrollback = scrollback;
        Self::with_config(config)
    }

    /// An engine built from `config`.
    #[must_use]
    pub fn with_config(config: Config) -> Self {
        Self {
            term: Terminal::new(config),
            events: Vec::new(),
            now: Instant::now(),
            marks: BTreeMap::new(),
        }
    }

    /// An engine of the case's size, with the scrollback, reply policy and features the case asks for.
    #[must_use]
    pub fn for_case(case: &SpecCase) -> Self {
        let mut config = Config::new(size(case.cols, case.rows));
        config.scrollback = case.config.scrollback.unwrap_or(SCROLLBACK);
        config.replies = case
            .config
            .replies_off
            .iter()
            .fold(ReplyKinds::V1_DEFAULT, |kinds, kind| kinds.without(*kind));
        if let Some(on) = case.config.kitty_keyboard {
            config.features.kitty_keyboard = on;
        }
        Self::with_config(config)
    }

    fn point(row: i64, col: usize) -> Point {
        Point {
            row,
            col: u16::try_from(col).unwrap_or(u16::MAX),
        }
    }
}

impl Engine for JettyVt {
    fn feed(&mut self, bytes: &[u8]) {
        self.term.feed(bytes, self.now, &mut self.events);
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        self.term.resize(size(cols, rows));
    }

    fn snap(&self) -> Snap {
        snap::snap(&self.term)
    }

    fn take_output(&mut self) -> Vec<Output> {
        self.events.drain(..).map(events::output).collect()
    }

    fn state(&self) -> Option<EngineState> {
        let modes = self.term.modes();
        let mode_set = |name: ModeName| match name {
            ModeName::Dec(mode) => modes.dec(mode),
            ModeName::Ansi(mode) => modes.ansi(mode),
            ModeName::Keypad => modes.keypad() == Keypad::Application,
        };
        let cursor = self.term.cursor();
        Some(EngineState {
            modes: ModeName::all()
                .map(|name| (name.name(), mode_set(name)))
                .collect(),
            kitty_flags: self.term.kitty_flags().bits(),
            modify_other_keys: modify_other_keys_level(modes.modify_other_keys()),
            cursor_shape: cursor_shape_name(cursor.shape),
            cursor_blink: cursor.blink,
        })
    }

    fn take_damage(&mut self) -> Option<DamageSnap> {
        let mut rows = Vec::new();
        let report = self.term.take_damage(self.now, &mut rows);
        Some(DamageSnap {
            rows: rows.into_iter().map(usize::from).collect(),
            full: report.full,
            cursor_or_modes: report.cursor_or_modes,
        })
    }

    fn host(&mut self, step: &SpecStep) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        match step {
            SpecStep::Key(event) => self.term.encode_key(event, &mut out),
            SpecStep::Paste(text) => self.term.encode_paste(text, &mut out),
            SpecStep::Commit(text) => self.term.encode_text(text, &mut out),
            SpecStep::Focus(focused) => self.term.encode_focus(*focused, &mut out),
            SpecStep::Mouse(event) => self.term.encode_mouse(event, &mut out),
            _ => return None,
        }
        Some(out)
    }

    fn scroll_viewport(&mut self, scroll: ViewportScroll) -> Option<()> {
        match scroll {
            ViewportScroll::By(delta) => self.term.scroll_viewport(delta),
            ViewportScroll::Bottom => self.term.scroll_viewport_to_bottom(),
        }
        Some(())
    }

    fn viewport(&self) -> Option<ViewportSnap> {
        let styles = self.term.styles();
        let rows = (0..self.term.size().rows())
            .map(|row| {
                self.term
                    .viewport_row(row)
                    .map_or_default(|row| row_text(&snap::cells(row, styles)))
            })
            .collect();
        Some(ViewportSnap {
            offset: self.term.viewport_offset(),
            rows,
        })
    }

    fn mark(&mut self, name: &str, at: (i64, usize)) -> Option<()> {
        let position = self.term.position_at(Self::point(at.0, at.1))?;
        self.marks.insert(name.to_owned(), position);
        Some(())
    }

    fn position(&self, name: &str) -> Option<PositionExpect> {
        let position = *self.marks.get(name)?;
        Some(
            self.term
                .locate(position)
                .map_or(PositionExpect::Gone, |at| {
                    PositionExpect::At(at.row, usize::from(at.col))
                }),
        )
    }

    fn query(&mut self, query: &Query) -> Option<QueryResult> {
        query::answer(self, query)
    }
}

/// jetty-vt as an engine under test. The case format is jetty-vt's, so it can express every case.
#[derive(Clone, Copy, Debug, Default)]
pub struct JettyVtUnderTest;

impl EngineUnderTest for JettyVtUnderTest {
    fn name(&self) -> &'static str {
        "jetty-vt"
    }

    fn supports(&self, _case: &SpecCase) -> Result<(), String> {
        Ok(())
    }

    fn build(&self, case: &SpecCase) -> Box<dyn Engine> {
        Box::new(JettyVt::for_case(case))
    }
}

#[cfg(test)]
mod tests {
    use jetty_vt::{Config, Size};

    use super::{Engine, JettyVt};

    fn run(mut engine: JettyVt) -> Vec<Vec<String>> {
        engine.feed(b"ab");
        engine
            .snap()
            .lines
            .iter()
            .map(|line| line.iter().map(|cell| cell.text.clone()).collect())
            .collect()
    }

    #[test]
    fn new_and_with_config_build_the_same_engine() {
        let by_new = run(JettyVt::new(5, 2, 10));
        let mut config = Config::new(Size::new(5, 2));
        config.scrollback = 10;
        let by_config = run(JettyVt::with_config(config));
        assert_eq!(by_new, by_config);
        assert_eq!(by_new.len(), 2);
        assert_eq!(by_new[0][..2], ["a", "b"]);
    }
}
