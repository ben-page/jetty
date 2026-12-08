//! What each engine can express: a case using more than an engine offers is not supported on it,
//! rather than silently passing or failing.

use super::EngineKind;
use crate::spec::{ATTR_NAMES, OutputExpect, SpecCase, SpecStep};

/// Attribute names rio-vt and alacritty can report: the first nine of [`ATTR_NAMES`].
const BASIC_ATTRS: usize = 9;

/// The events rio-vt and alacritty report: the first word of an event's text.
const BASIC_EVENTS: [&str; 3] = ["bell", "title", "title-reset"];

impl EngineKind {
    /// Whether the engine can run `case`.
    ///
    /// # Errors
    ///
    /// Names the first step, setting or expectation the engine cannot express.
    pub fn supports(self, case: &SpecCase) -> Result<(), String> {
        match self {
            EngineKind::JettyVt => Ok(()),
            EngineKind::Alacritty | EngineKind::Rio => basic_engine_supports(case),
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
        if let Some(name) = names.into_iter().find(|name| {
            !ATTR_NAMES[..BASIC_ATTRS]
                .iter()
                .any(|(known, _)| known == name)
        }) {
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
