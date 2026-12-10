//! The reference engines: `alacritty_terminal` and `rio-vt` as engines under test beside jetty-vt, and
//! what they cannot express. `vt-diff`'s runner, measurements and ratchet reach them only through
//! [`EngineUnderTest`].

use vt_diff::SCROLLBACK;
use vt_diff::conformance::EngineUnderTest;
use vt_diff::engine::{Engine, JettyVtUnderTest};
use vt_diff::spec::{OutputExpect, SpecCase, SpecStep};

use crate::engine::{Alacritty, Rio};

/// Attribute names rio-vt and alacritty can report, by name: every other name in
/// [`ATTR_NAMES`](vt_diff::spec::ATTR_NAMES) is not supported, wherever it sits in that list.
const BASIC_ATTRS: [&str; 9] = [
    "bold",
    "italic",
    "underline",
    "inverse",
    "dim",
    "strike",
    "hidden",
    "double-underline",
    "undercurl",
];

/// The events rio-vt and alacritty report: the first word of an event's text.
const BASIC_EVENTS: [&str; 3] = ["bell", "title", "title-reset"];

/// An engine a case runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineKind {
    /// `alacritty_terminal`.
    Alacritty,
    /// `rio-vt`.
    Rio,
    /// `jetty-vt`, Jetty's engine.
    JettyVt,
}

impl EngineKind {
    /// Every engine.
    pub const ALL: [EngineKind; 3] = [EngineKind::Alacritty, EngineKind::Rio, EngineKind::JettyVt];

    /// The two reference engines, whose known failures `known-failures.toml` lists.
    pub const REFERENCES: [EngineKind; 2] = [EngineKind::Alacritty, EngineKind::Rio];

    /// The engine's name as printed in reports and written in `known-failures.toml`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            EngineKind::Alacritty => "alacritty",
            EngineKind::Rio => "rio",
            EngineKind::JettyVt => "jetty-vt",
        }
    }
}

/// These engines, boxed for the runner.
#[must_use]
pub fn boxed(kinds: &[EngineKind]) -> Vec<Box<dyn EngineUnderTest>> {
    kinds
        .iter()
        .map(|kind| Box::new(*kind) as Box<dyn EngineUnderTest>)
        .collect()
}

impl EngineUnderTest for EngineKind {
    fn name(&self) -> &str {
        EngineKind::name(*self)
    }

    /// Names the first step, setting or expectation the engine cannot express.
    fn supports(&self, case: &SpecCase) -> Result<(), String> {
        match self {
            EngineKind::JettyVt => JettyVtUnderTest.supports(case),
            EngineKind::Alacritty | EngineKind::Rio => basic_engine_supports(case),
        }
    }

    fn build(&self, case: &SpecCase) -> Box<dyn Engine> {
        let (cols, rows) = (case.cols, case.rows);
        let scrollback = case.config.scrollback.unwrap_or(SCROLLBACK);
        match self {
            EngineKind::Alacritty => Box::new(Alacritty::new(cols, rows, scrollback)),
            EngineKind::Rio => Box::new(Rio::new(cols, rows, scrollback)),
            EngineKind::JettyVt => JettyVtUnderTest.build(case),
        }
    }
}

fn basic_engine_supports(case: &SpecCase) -> Result<(), String> {
    let config = &case.config;
    if !config.replies_off.is_empty() {
        return Err("config replies_off".to_owned());
    }
    if config.kitty_keyboard.is_some() {
        return Err("config kitty_keyboard".to_owned());
    }
    if let Some(step) = case
        .steps
        .iter()
        .find(|s| !matches!(s, SpecStep::Bytes(_) | SpecStep::Resize(..)))
    {
        return Err(format!("step {}", step_name(step)));
    }
    let e = &case.expect;
    let unexpressed = [
        ("modes", e.modes.is_some()),
        ("kitty_flags", e.kitty_flags.is_some()),
        ("modify_other_keys", e.modify_other_keys.is_some()),
        ("cursor_shape", e.cursor_shape.is_some()),
        ("cursor_blink", e.cursor_blink.is_some()),
        ("damage", e.damage.is_some()),
        ("positions", !e.positions.is_empty()),
        ("viewport", e.viewport.is_some()),
    ];
    if let Some((name, _)) = unexpressed.iter().find(|(_, set)| *set) {
        return Err(format!("expectation {name}"));
    }
    for cell in &e.cells {
        if cell.underline_color.is_some() {
            return Err("expectation cells underline_color".to_owned());
        }
        let names = cell.attrs.iter().flatten();
        if let Some(name) = names
            .into_iter()
            .find(|name| !BASIC_ATTRS.contains(&name.as_str()))
        {
            return Err(format!("attribute {name}"));
        }
    }
    for entry in e.output.iter().flatten() {
        match entry {
            OutputExpect::Reply(_) => {}
            OutputExpect::Input(_) => return Err("output input entry".to_owned()),
            OutputExpect::Event(text) => {
                let kind = text.split(' ').next().unwrap_or_default();
                if !BASIC_EVENTS.contains(&kind) {
                    return Err(format!("event {kind}"));
                }
            }
        }
    }
    Ok(())
}

fn step_name(step: &SpecStep) -> &'static str {
    match step {
        SpecStep::Bytes(_) => "bytes",
        SpecStep::Resize(..) => "resize",
        SpecStep::TakeDamage => "take_damage",
        SpecStep::Key(_) => "key",
        SpecStep::Paste(_) => "paste",
        SpecStep::Commit(_) => "commit",
        SpecStep::Focus(_) => "focus",
        SpecStep::Mouse(_) => "mouse",
        SpecStep::ScrollViewport(_) => "scroll_viewport",
        SpecStep::Mark { .. } => "mark",
        SpecStep::Query { .. } => "query",
    }
}

#[cfg(test)]
mod tests;
