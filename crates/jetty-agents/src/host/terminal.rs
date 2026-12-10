//! One terminal as the host sees it, and the loop that runs its monitor.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use jetty_core::TerminalId;
use jetty_core::{
    ActivityEvent, AdapterId, AgentInput, AgentMonitor, AgentOutput, Detection, ForegroundProcess,
};
use jetty_core::{truncate_bytes, truncate_chars};

use crate::files::{self, Watch};
use crate::guard::guarded;
use crate::service::{AgentEvent, AgentSink};
use crate::{MAX_COMMAND_TEXT_CHARS, MAX_OUTPUT_BYTES, MAX_TITLE_CHARS};

/// Most monitor steps one input may cause (each answered read is a step); past it the rest is
/// dropped, so a monitor that keeps asking cannot hold the host thread.
const MAX_STEPS: usize = 4096;

/// Cuts the agent-supplied text of `event` to the host's caps, on a character boundary, and frees
/// what was cut (`String::truncate` alone keeps the allocation).
fn cut_event(event: &mut ActivityEvent) {
    match event {
        ActivityEvent::CommandStarted { command, .. } => {
            if truncate_chars(command, MAX_COMMAND_TEXT_CHARS) {
                command.shrink_to_fit();
            }
        }
        ActivityEvent::CommandFinished { output, .. } => {
            if truncate_bytes(output, MAX_OUTPUT_BYTES) {
                output.shrink_to_fit();
            }
        }
    }
}

/// The adapter running a terminal's monitor.
pub(super) struct Agent {
    pub(super) adapter: usize,
    pub(super) detection: Detection,
    pub(super) monitor: Box<dyn AgentMonitor>,
    /// The adapter's file roots: a read or watch outside them is refused.
    pub(super) roots: Arc<[PathBuf]>,
    pub(super) watches: Vec<Watch>,
}

/// What the host knows about one terminal.
#[derive(Default)]
pub(super) struct Terminal {
    pub(super) cwd: Option<String>,
    pub(super) profile_adapter: Option<AdapterId>,
    /// The foreground process group's leader the server last reported.
    pub(super) foreground_pid: Option<u32>,
    /// Whether that is the terminal's shell.
    pub(super) foreground_shell: bool,
    /// The leader's identity when last looked up.
    pub(super) leader: Option<ForegroundProcess>,
    /// The process of the foreground group an adapter recognised, else the leader.
    pub(super) foreground: Option<ForegroundProcess>,
    /// The identity files the adapters named for `foreground`, as read.
    pub(super) identity_files: Vec<(String, Vec<u8>)>,
    /// Whether an adapter recognised `foreground` by process.
    pub(super) matched: bool,
    /// Polls since the foreground changed while an unrecognised program is sampled again;
    /// `None` once that window is over.
    pub(super) recheck_poll: Option<u8>,
    /// Whether a hook event arrived since the shell last had the foreground.
    pub(super) hook_seen: bool,
    pub(super) status_app: Option<String>,
    pub(super) agent: Option<Agent>,
}

/// Where one [`drive`] sends its events: activity is collected and sent as one
/// [`AgentEvent::Activity`], flushed before any other event so the order holds, and at the
/// end.
struct Out<'a> {
    sink: &'a dyn AgentSink,
    terminal: TerminalId,
    activity: Vec<ActivityEvent>,
}

impl Out<'_> {
    fn event(&mut self, ev: AgentEvent) {
        self.flush();
        self.sink.event(ev);
    }

    fn flush(&mut self) {
        if !self.activity.is_empty() {
            self.sink.event(AgentEvent::Activity {
                terminal: self.terminal,
                events: std::mem::take(&mut self.activity),
            });
        }
    }
}

/// Acts on `outputs`, then hands each queued input to `t`'s monitor and acts on what it returns,
/// until nothing is left: answered reads and first watch polls go back on the queue. The activity
/// found meanwhile reaches the sink as one event (or one per run between other events).
pub(super) fn drive(
    sink: &dyn AgentSink,
    terminal: TerminalId,
    t: &mut Terminal,
    queue: VecDeque<AgentInput>,
    outputs: Vec<AgentOutput>,
) {
    let mut out = Out {
        sink,
        terminal,
        activity: Vec::new(),
    };
    run(&mut out, t, queue, outputs);
    out.flush();
}

fn run(
    out: &mut Out<'_>,
    t: &mut Terminal,
    mut queue: VecDeque<AgentInput>,
    outputs: Vec<AgentOutput>,
) {
    let terminal = out.terminal;
    let Some(agent) = t.agent.as_mut() else {
        return;
    };
    for o in outputs {
        act(out, agent, o, &mut queue);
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
            out.event(AgentEvent::Ended { terminal });
            return;
        };
        for o in outputs {
            act(out, agent, o, &mut queue);
        }
    }
}

/// Performs one monitor output: facts go out, reads and watches are done here.
fn act(out: &mut Out<'_>, agent: &mut Agent, o: AgentOutput, queue: &mut VecDeque<AgentInput>) {
    let terminal = out.terminal;
    match o {
        AgentOutput::Title(mut title) => {
            if truncate_chars(&mut title, MAX_TITLE_CHARS) {
                title.shrink_to_fit();
            }
            out.event(AgentEvent::Title { terminal, title });
        }
        AgentOutput::Session(session) => out.event(AgentEvent::Session { terminal, session }),
        AgentOutput::Activity(mut event) => {
            cut_event(&mut event);
            out.activity.push(event);
        }
        AgentOutput::ActivityReset => out.event(AgentEvent::ActivityReset { terminal }),
        AgentOutput::Read { path, max_bytes } => {
            if let Some(open) = files::confine(&agent.roots, &path) {
                queue.push_back(files::read_at(&open, &path, max_bytes));
            } else {
                tracing::debug!(path = %path.escape_debug(), "agent read outside its file roots");
                queue.push_back(AgentInput::FileMissing { path });
            }
        }
        AgentOutput::Watch { path } => {
            let Some(open) = files::confine(&agent.roots, &path) else {
                tracing::debug!(path = %path.escape_debug(), "agent watch outside its file roots");
                return;
            };
            agent.watches.retain(|w| w.path() != path);
            let mut w = Watch::at(path, open);
            queue.extend(w.poll());
            agent.watches.push(w);
        }
        AgentOutput::Unwatch { path } => agent.watches.retain(|w| w.path() != path),
    }
}
