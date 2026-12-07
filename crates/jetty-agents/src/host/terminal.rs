//! One terminal as the host sees it, and the loop that runs its monitor.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};

use jetty_core::agent::{
    AdapterId, AgentInput, AgentMonitor, AgentOutput, Detection, ForegroundProcess,
};
use jetty_core::ids::TerminalId;

use crate::files::{self, Watch};
use crate::service::{AgentEvent, AgentSink};

/// Most monitor steps one input may cause (each answered read is a step); past it the rest is
/// dropped, so a monitor that keeps asking cannot hold the host thread.
const MAX_STEPS: usize = 4096;

/// Runs `f`, turning a panic into `None` (logged): a misbehaving adapter loses its terminal,
/// never the host (standards §2, panics).
pub(super) fn guarded<R>(what: &str, f: impl FnOnce() -> R) -> Option<R> {
    let r = catch_unwind(AssertUnwindSafe(f));
    if r.is_err() {
        tracing::error!(what, "agent adapter panicked");
    }
    r.ok()
}

/// The adapter running a terminal's monitor.
pub(super) struct Agent {
    pub(super) adapter: usize,
    pub(super) detection: Detection,
    pub(super) monitor: Box<dyn AgentMonitor>,
    pub(super) watches: Vec<Watch>,
}

/// What the host knows about one terminal.
#[derive(Default)]
pub(super) struct Terminal {
    pub(super) cwd: Option<String>,
    pub(super) profile_adapter: Option<AdapterId>,
    /// The foreground pid the server last reported.
    pub(super) foreground_pid: Option<u32>,
    /// That process's identity when last looked up.
    pub(super) foreground: Option<ForegroundProcess>,
    pub(super) status_app: Option<String>,
    pub(super) agent: Option<Agent>,
}

/// Acts on `outputs`, then hands each queued input to `t`'s monitor and acts on what it returns,
/// until nothing is left: answered reads and first watch polls go back on the queue.
pub(super) fn drive(
    sink: &dyn AgentSink,
    terminal: TerminalId,
    t: &mut Terminal,
    mut queue: VecDeque<AgentInput>,
    outputs: Vec<AgentOutput>,
) {
    let Some(agent) = t.agent.as_mut() else {
        return;
    };
    for out in outputs {
        act(sink, terminal, agent, out, &mut queue);
    }
    let mut steps = 0;
    while let Some(input) = queue.pop_front() {
        steps += 1;
        if steps > MAX_STEPS {
            tracing::warn!(
                terminal = terminal.get(),
                "agent monitor kept asking; inputs dropped"
            );
            return;
        }
        let Some(outputs) = guarded("monitor input", || agent.monitor.handle(input)) else {
            t.agent = None;
            sink.event(AgentEvent::Ended { terminal });
            return;
        };
        for out in outputs {
            act(sink, terminal, agent, out, &mut queue);
        }
    }
}

/// Performs one monitor output: facts go to the sink, reads and watches are done here.
fn act(
    sink: &dyn AgentSink,
    terminal: TerminalId,
    agent: &mut Agent,
    out: AgentOutput,
    queue: &mut VecDeque<AgentInput>,
) {
    match out {
        AgentOutput::Title(title) => sink.event(AgentEvent::Title { terminal, title }),
        AgentOutput::Session(session) => sink.event(AgentEvent::Session { terminal, session }),
        AgentOutput::Activity(event) => sink.event(AgentEvent::Activity { terminal, event }),
        AgentOutput::ActivityReset => sink.event(AgentEvent::ActivityReset { terminal }),
        AgentOutput::Read { path } => queue.push_back(files::read(&path)),
        AgentOutput::Watch { path, from } => {
            agent.watches.retain(|w| w.path() != path);
            let mut w = Watch::new(path, from);
            queue.extend(w.poll());
            agent.watches.push(w);
        }
        AgentOutput::Unwatch { path } => agent.watches.retain(|w| w.path() != path),
    }
}
