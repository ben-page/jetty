//! The per-terminal status engine: from reports, command marks, output and focus signals to the
//! attention state shown on a tab. Pure: the caller passes `now` (time since server start).

use std::time::Duration;

use crate::command::CommandEvent;

/// The most status records one terminal keeps.
pub const MAX_RECORDS: usize = 64;

/// A terminal's attention state. Declaration order is loudness: greater is louder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Status {
    /// Nothing to show.
    #[default]
    Idle,
    /// Output arrived while the terminal was not visible.
    NewOutput,
    /// Something is running.
    Working,
    /// Output flowed, then stopped: the program may be waiting.
    GoneQuiet,
    /// Work finished.
    Done,
    /// Work failed.
    Failed,
    /// A program needs the user.
    NeedsYou,
}

/// The loudest of `it`; [`Status::Idle`] when empty.
pub fn loudest(it: impl IntoIterator<Item = Status>) -> Status {
    it.into_iter().max().unwrap_or_default()
}

/// The time limits the engine applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusThresholds {
    /// A foreground command running this long counts as working.
    pub long_running: Duration,
    /// Silence this long after a busy spell is "gone quiet".
    pub quiet_after: Duration,
    /// Output must have flowed this long before silence counts as "went quiet".
    pub busy_min: Duration,
}

impl Default for StatusThresholds {
    fn default() -> Self {
        Self {
            long_running: Duration::from_secs(10),
            quiet_after: Duration::from_secs(30),
            busy_min: Duration::from_secs(2),
        }
    }
}

/// The state a program reports (OSC 7501).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportState {
    /// Idle.
    Idle,
    /// Working.
    Working,
    /// Finished its work.
    Done,
    /// Blocked on the user.
    Blocked,
    /// Failed.
    Error,
    /// Remove the record (and its subtree).
    Clear,
}

/// A validated status report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusReport {
    /// The reported state.
    pub state: ReportState,
    /// The record id; `/` separates levels. `None` is the root record.
    pub id: Option<String>,
    /// The program's name.
    pub app: Option<String>,
    /// The program's title for this terminal.
    pub title: Option<String>,
    /// A short message.
    pub msg: Option<String>,
}

impl StatusReport {
    /// Whether this report, arriving after `older`, makes `older` redundant: the engine keys
    /// records by id and replaces one wholesale, so a newer report for the same id leaves
    /// nothing of an older one, provided both are clears or neither is. A clear removes the id's
    /// whole subtree, so a later non-clear never supersedes it.
    #[must_use]
    pub fn supersedes(&self, older: &Self) -> bool {
        (self.state == ReportState::Clear) == (older.state == ReportState::Clear)
            && self.id == older.id
    }
}

/// A signal for the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusInput {
    /// A program's report.
    Report(StatusReport),
    /// A desktop notification request; the text is `TerminalNotification::status_text`.
    Notification(String),
    /// The bell rang.
    Bell,
    /// A command mark. Only the variant and the exit status are read.
    Command(CommandEvent),
    /// Output arrived.
    Output,
    /// The user typed into the terminal.
    UserInput,
    /// Whether a shell (not another program) owns the foreground.
    ForegroundShell(bool),
    /// Whether the terminal is on screen.
    Visible(bool),
    /// The user looked at the terminal.
    Seen,
}

#[derive(Clone, Debug)]
struct Record {
    id: Option<String>,
    state: ReportState,
    app: Option<String>,
    title: Option<String>,
    msg: Option<String>,
    updated: u64,
    /// A Done or Error record still present when the shell took the foreground back: its
    /// program is gone, so it gives its status and message only.
    result: bool,
}

impl Record {
    fn status(&self) -> Status {
        match self.state {
            ReportState::Blocked => Status::NeedsYou,
            ReportState::Error => Status::Failed,
            ReportState::Done => Status::Done,
            ReportState::Working => Status::Working,
            ReportState::Idle | ReportState::Clear => Status::Idle,
        }
    }

    fn depth(&self) -> usize {
        self.id.as_deref().map_or(0, |i| i.split('/').count())
    }
}

/// Whether `id` is `prefix` or below it.
fn in_subtree(id: &str, prefix: &str) -> bool {
    id == prefix
        || id
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[derive(Clone, Copy, Debug)]
struct RunningCommand {
    started: Duration,
    /// A non-shell foreground process was seen since it started.
    saw_program: bool,
    /// It has run long enough, with a program in the foreground, to count as working.
    working: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Foreground {
    Shell,
    Program,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Visibility {
    Visible,
    Hidden,
}

/// A bell or notification waiting for the user; the text is the notification's, if any.
#[derive(Clone, Debug)]
struct Attention {
    text: Option<String>,
}

/// Burst of output: when it began and when it last flowed.
#[derive(Clone, Copy, Debug)]
struct Burst {
    start: Duration,
    last: Duration,
}

/// The status engine of one terminal.
#[derive(Clone, Debug)]
pub struct StatusEngine {
    t: StatusThresholds,
    records: Vec<Record>,
    counter: u64,
    foreground: Foreground,
    visibility: Visibility,
    new_output: bool,
    command: Option<RunningCommand>,
    command_result: Option<Status>,
    burst: Option<Burst>,
    gone_quiet: bool,
    attention: Option<Attention>,
}

impl StatusEngine {
    /// Replaces the time limits; the next tick applies them to running timers.
    pub fn set_thresholds(&mut self, t: StatusThresholds) {
        self.t = t;
    }

    /// An engine with the given thresholds, for a visible terminal with a shell in the foreground.
    pub fn new(t: StatusThresholds) -> Self {
        Self {
            t,
            records: Vec::new(),
            counter: 0,
            foreground: Foreground::Shell,
            visibility: Visibility::Visible,
            new_output: false,
            command: None,
            command_result: None,
            burst: None,
            gone_quiet: false,
            attention: None,
        }
    }

    /// Applies `input` at `now`. True when [`status`](Self::status),
    /// [`message`](Self::message) or [`title`](Self::title) changed.
    pub fn apply(&mut self, input: StatusInput, now: Duration) -> bool {
        let before = self.snapshot();
        self.expire(now);
        self.handle(input, now);
        self.expire(now);
        before != self.snapshot()
    }

    /// Lets time-based states fire. True when status, message or title changed.
    pub fn tick(&mut self, now: Duration) -> bool {
        let before = self.snapshot();
        self.expire(now);
        before != self.snapshot()
    }

    /// The current attention state.
    pub fn status(&self) -> Status {
        loudest(
            self.records
                .iter()
                .map(Record::status)
                .chain(
                    self.command
                        .is_some_and(|c| c.working)
                        .then_some(Status::Working),
                )
                .chain(self.command_result)
                .chain(self.gone_quiet.then_some(Status::GoneQuiet))
                .chain(self.attention.is_some().then_some(Status::NeedsYou))
                .chain(self.new_output.then_some(Status::NewOutput)),
        )
    }

    /// The message to show: from the loudest record that has one, else the notification text.
    pub fn message(&self) -> Option<&str> {
        self.records
            .iter()
            .filter(|r| r.status() != Status::Idle && r.msg.is_some())
            .max_by_key(|r| (r.status(), r.updated))
            .and_then(|r| r.msg.as_deref())
            .or(self.attention.as_ref().and_then(|a| a.text.as_deref()))
    }

    /// The root record's app name, or the nearest record's.
    pub fn app(&self) -> Option<&str> {
        self.records
            .iter()
            .filter(|r| r.app.is_some())
            .min_by_key(|r| r.depth())
            .and_then(|r| r.app.as_deref())
    }

    /// The root record's title.
    pub fn title(&self) -> Option<&str> {
        self.records
            .iter()
            .find(|r| r.id.is_none())
            .and_then(|r| r.title.as_deref())
    }

    /// When [`tick`](Self::tick) next needs to run, if a timer is pending.
    pub fn next_deadline(&self) -> Option<Duration> {
        let command = self
            .command
            .filter(|c| c.saw_program && !c.working)
            .map(|c| c.started + self.t.long_running);
        let quiet = if self.foreground == Foreground::Shell || self.gone_quiet {
            None
        } else {
            self.burst
                .filter(|b| b.last.saturating_sub(b.start) >= self.t.busy_min)
                .map(|b| b.last + self.t.quiet_after)
        };
        command.into_iter().chain(quiet).min()
    }

    fn snapshot(&self) -> (Status, Option<String>, Option<String>) {
        (
            self.status(),
            self.message().map(str::to_owned),
            self.title().map(str::to_owned),
        )
    }

    fn expire(&mut self, now: Duration) {
        if let Some(c) = &mut self.command
            && c.saw_program
            && now >= c.started + self.t.long_running
        {
            c.working = true;
        }
        if self.foreground == Foreground::Program
            && let Some(b) = self.burst
            && b.last.saturating_sub(b.start) >= self.t.busy_min
            && now >= b.last + self.t.quiet_after
        {
            self.gone_quiet = true;
            self.burst = None;
        }
    }

    fn handle(&mut self, input: StatusInput, now: Duration) {
        match input {
            StatusInput::Report(r) => self.report(r),
            StatusInput::Notification(text) => {
                if self.may_attract() {
                    self.attention = Some(Attention { text: Some(text) });
                }
            }
            StatusInput::Bell => {
                if self.may_attract() {
                    self.attention = Some(Attention { text: None });
                }
            }
            StatusInput::Command(CommandEvent::Prompt) => {
                self.command = None;
                self.shell_in_foreground();
            }
            StatusInput::Command(CommandEvent::Started(_)) => {
                self.command = Some(RunningCommand {
                    started: now,
                    saw_program: false,
                    working: false,
                });
                self.command_result = None;
            }
            StatusInput::Command(CommandEvent::Finished(f)) => {
                if let Some(c) = self.command.take()
                    && c.working
                {
                    self.command_result = Some(match f.exit {
                        Some(code) if code != 0 => Status::Failed,
                        _ => Status::Done,
                    });
                }
            }
            StatusInput::Output => {
                self.gone_quiet = false;
                self.burst = Some(match self.burst {
                    Some(b) if now < b.last + self.t.quiet_after => Burst { last: now, ..b },
                    _ => Burst {
                        start: now,
                        last: now,
                    },
                });
                if self.visibility == Visibility::Hidden {
                    self.new_output = true;
                }
            }
            StatusInput::UserInput => {
                self.attention = None;
                self.gone_quiet = false;
                self.burst = None;
            }
            StatusInput::ForegroundShell(true) => self.shell_in_foreground(),
            StatusInput::ForegroundShell(false) => {
                if let Some(c) = &mut self.command {
                    c.saw_program = true;
                }
                if self.foreground == Foreground::Shell {
                    self.foreground = Foreground::Program;
                    self.burst = None;
                    self.gone_quiet = false;
                }
            }
            StatusInput::Visible(v) => {
                self.visibility = if v {
                    Visibility::Visible
                } else {
                    Visibility::Hidden
                }
            }
            StatusInput::Seen => {
                self.new_output = false;
                self.command_result = None;
                let shell = self.foreground == Foreground::Shell;
                self.records.retain_mut(|r| {
                    if !matches!(r.state, ReportState::Done | ReportState::Error) {
                        return true;
                    }
                    if shell || r.result {
                        return false;
                    }
                    r.state = ReportState::Idle;
                    r.msg = None;
                    true
                });
            }
        }
    }

    /// A bell or notification counts only for a non-shell program with no status record; an
    /// unseen result belongs to a program that has ended.
    fn may_attract(&self) -> bool {
        self.foreground == Foreground::Program && self.records.iter().all(|r| r.result)
    }

    fn shell_in_foreground(&mut self) {
        self.foreground = Foreground::Shell;
        self.records
            .retain(|r| matches!(r.state, ReportState::Done | ReportState::Error));
        for r in &mut self.records {
            r.result = true;
            r.app = None;
            r.title = None;
        }
        self.burst = None;
        self.gone_quiet = false;
        self.attention = None;
    }

    fn report(&mut self, r: StatusReport) {
        self.counter += 1;
        if r.state == ReportState::Clear {
            match r.id.as_deref() {
                None => self.records.clear(),
                Some(prefix) => self
                    .records
                    .retain(|rec| !rec.id.as_deref().is_some_and(|i| in_subtree(i, prefix))),
            }
            return;
        }
        let record = Record {
            id: r.id,
            state: r.state,
            app: r.app,
            title: r.title,
            msg: r.msg,
            updated: self.counter,
            result: false,
        };
        if let Some(slot) = self.records.iter_mut().find(|x| x.id == record.id) {
            *slot = record;
            return;
        }
        if self.records.len() >= MAX_RECORDS
            && let Some(oldest) = self
                .records
                .iter()
                .enumerate()
                .min_by_key(|(_, x)| x.updated)
                .map(|(i, _)| i)
        {
            self.records.swap_remove(oldest);
        }
        self.records.push(record);
    }
}

#[cfg(test)]
mod tests;
