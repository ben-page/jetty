//! Runs a case's steps on an engine and collects everything its expectations may ask about.

use std::collections::BTreeMap;

use crate::engine::{DamageSnap, Engine, EngineState, Output, Snap, ViewportSnap};
use crate::spec::{PositionExpect, SpecCase, SpecStep};

/// What an engine did and showed over one case.
pub(super) struct Observed {
    pub(super) snap: Snap,
    pub(super) state: Option<EngineState>,
    /// Everything the engine sent, in order, host input included.
    pub(super) output: Vec<Output>,
    /// Taken after the last step, only when the case expects damage.
    pub(super) damage: Option<DamageSnap>,
    pub(super) viewport: Option<ViewportSnap>,
    /// Where each mark the case expects ended up; `None` when the engine could not say.
    pub(super) positions: BTreeMap<String, Option<PositionExpect>>,
    /// The query steps whose answer differs from the expected one.
    pub(super) query_mismatches: Vec<String>,
}

pub(super) fn observe(case: &SpecCase, engine: &mut dyn Engine) -> Observed {
    let mut output = Vec::new();
    let mut query_mismatches = Vec::new();
    for (index, step) in case.steps.iter().enumerate() {
        match step {
            SpecStep::Bytes(bytes) => engine.feed(bytes),
            SpecStep::Resize(cols, rows) => engine.resize(*cols, *rows),
            SpecStep::TakeDamage => {
                engine.take_damage();
            }
            SpecStep::Key(_)
            | SpecStep::Paste(_)
            | SpecStep::Commit(_)
            | SpecStep::Focus(_)
            | SpecStep::Mouse(_) => {
                output.extend(engine.take_output());
                output.extend(
                    engine
                        .host(step)
                        .filter(|bytes| !bytes.is_empty())
                        .map(Output::Input),
                );
            }
            SpecStep::ScrollViewport(scroll) => {
                engine.scroll_viewport(*scroll);
            }
            SpecStep::Mark { name, at } => {
                engine.mark(name, *at);
            }
            SpecStep::Query { query, result } => match engine.query(query) {
                Some(got) if got == *result => {}
                Some(got) => query_mismatches.push(format!(
                    "step {index} query: expected {result:?} got {got:?}"
                )),
                None => query_mismatches
                    .push(format!("step {index} query: the engine could not answer")),
            },
        }
        output.extend(engine.take_output());
    }
    let expect = &case.expect;
    Observed {
        snap: engine.snap(),
        state: engine.state(),
        damage: expect.damage.as_ref().and_then(|_| engine.take_damage()),
        viewport: expect.viewport.as_ref().and_then(|_| engine.viewport()),
        positions: expect
            .positions
            .keys()
            .map(|name| (name.clone(), engine.position(name)))
            .collect(),
        output,
        query_mismatches,
    }
}
