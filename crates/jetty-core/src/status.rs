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

/// Why a program is blocked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockedKind {
    /// It wants a permission.
    Permission,
    /// It asks a question.
    Question,
    /// It needs authentication.
    Auth,
}

/// A validated status report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusReport {
    /// The reported state.
    pub state: ReportState,
    /// The record id; `/` separates levels. `None` is the root record.
    pub id: Option<String>,
    /// Why it is blocked, when it is.
    pub kind: Option<BlockedKind>,
    /// Progress, 0 to 100.
    pub progress: Option<u8>,
    /// The program's name.
    pub app: Option<String>,
    /// The program's title for this terminal.
    pub title: Option<String>,
    /// A short message.
    pub msg: Option<String>,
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
            StatusInput::Command(CommandEvent::Prompt { .. }) => {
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
mod tests {
    use super::*;
    use crate::command::{CommandRun, FinishedCommand};

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    fn engine() -> StatusEngine {
        StatusEngine::new(StatusThresholds::default())
    }

    #[test]
    fn set_thresholds_applies_to_a_running_command() {
        let run = |new: Option<StatusThresholds>| {
            let mut e = engine();
            e.apply(started(), secs(0));
            e.apply(StatusInput::ForegroundShell(false), secs(0));
            if let Some(t) = new {
                e.set_thresholds(t);
            }
            let changed = e.tick(secs(2));
            (changed, e.status())
        };
        assert_eq!(run(None), (false, Status::Idle));
        let short = StatusThresholds {
            long_running: secs(1),
            ..StatusThresholds::default()
        };
        assert_eq!(run(Some(short)), (true, Status::Working));
    }

    fn report(state: ReportState, id: Option<&str>) -> StatusReport {
        StatusReport {
            state,
            id: id.map(str::to_owned),
            kind: None,
            progress: None,
            app: None,
            title: None,
            msg: None,
        }
    }

    fn rep(e: &mut StatusEngine, state: ReportState, id: Option<&str>) {
        e.apply(StatusInput::Report(report(state, id)), secs(0));
    }

    fn started() -> StatusInput {
        StatusInput::Command(CommandEvent::Started(CommandRun {
            text: None,
            trusted: false,
            started_ms: 1_000,
        }))
    }

    fn finished(exit: Option<i32>) -> StatusInput {
        StatusInput::Command(CommandEvent::Finished(FinishedCommand {
            text: None,
            trusted: false,
            exit,
            started_ms: 1_000,
            ended_ms: 13_000,
        }))
    }

    fn prompt() -> StatusInput {
        StatusInput::Command(CommandEvent::Prompt { at_ms: 0 })
    }

    #[test]
    fn loudest_follows_declared_order() {
        use Status::*;
        assert_eq!(loudest([Working, Done, NewOutput]), Done);
        assert_eq!(loudest([]), Idle);
        assert!(NeedsYou > Failed);
        assert!(Failed > Done);
        assert!(Done > GoneQuiet);
        assert!(GoneQuiet > Working);
        assert!(Working > NewOutput);
        assert!(NewOutput > Idle);
    }

    #[test]
    fn report_states_map() {
        let cases = [
            (ReportState::Blocked, Status::NeedsYou),
            (ReportState::Error, Status::Failed),
            (ReportState::Done, Status::Done),
            (ReportState::Working, Status::Working),
            (ReportState::Idle, Status::Idle),
        ];
        for (state, want) in cases {
            let mut e = engine();
            rep(&mut e, state, None);
            assert_eq!(e.status(), want, "{state:?}");
        }
        let mut e = engine();
        let mut r = report(ReportState::Working, None);
        r.msg = Some("compiling".into());
        assert!(e.apply(StatusInput::Report(r), secs(0)));
        assert_eq!(e.message(), Some("compiling"));
    }

    #[test]
    fn records_combine_loudest_and_clear_subtrees() {
        let mut e = engine();
        rep(&mut e, ReportState::Idle, None);
        rep(&mut e, ReportState::Blocked, Some("build/test"));
        assert_eq!(e.status(), Status::NeedsYou);
        rep(&mut e, ReportState::Working, Some("build"));
        rep(&mut e, ReportState::Clear, Some("build"));
        assert_eq!(e.status(), Status::Idle);
        rep(&mut e, ReportState::Blocked, Some("a"));
        rep(&mut e, ReportState::Working, Some("b/c"));
        rep(&mut e, ReportState::Clear, None);
        assert_eq!(e.status(), Status::Idle);
        assert!(e.records.is_empty());
    }

    #[test]
    fn clear_by_prefix_keeps_siblings_with_a_shared_prefix() {
        let mut e = engine();
        rep(&mut e, ReportState::Blocked, Some("build2"));
        rep(&mut e, ReportState::Working, Some("build/x"));
        rep(&mut e, ReportState::Clear, Some("build"));
        assert_eq!(e.status(), Status::NeedsYou);
    }

    #[test]
    fn report_replaces_whole_record() {
        let mut e = engine();
        let mut r = report(ReportState::Working, Some("x"));
        r.msg = Some("one".into());
        e.apply(StatusInput::Report(r), secs(0));
        assert_eq!(e.message(), Some("one"));
        assert!(e.apply(
            StatusInput::Report(report(ReportState::Working, Some("x"))),
            secs(1)
        ));
        assert_eq!(e.message(), None);
    }

    #[test]
    fn app_and_title_come_from_root_or_nearest() {
        let mut e = engine();
        let mut r = report(ReportState::Working, Some("a/b/c"));
        r.app = Some("deep".into());
        e.apply(StatusInput::Report(r), secs(0));
        let mut r = report(ReportState::Working, Some("a"));
        r.app = Some("near".into());
        r.title = Some("child title".into());
        e.apply(StatusInput::Report(r), secs(0));
        assert_eq!(e.app(), Some("near"));
        assert_eq!(e.title(), None);
        let mut r = report(ReportState::Idle, None);
        r.app = Some("root".into());
        r.title = Some("T".into());
        e.apply(StatusInput::Report(r), secs(0));
        assert_eq!(e.app(), Some("root"));
        assert_eq!(e.title(), Some("T"));
    }

    fn full_report(state: ReportState, id: Option<&str>, title: &str, app: &str) -> StatusInput {
        let mut r = report(state, id);
        r.title = Some(title.into());
        r.app = Some(app.into());
        StatusInput::Report(r)
    }

    #[test]
    fn a_record_that_outlives_its_program_frees_the_title_and_the_bell() {
        let mut e = engine();
        e.apply(StatusInput::ForegroundShell(false), secs(0));
        e.apply(full_report(ReportState::Done, None, "X", "agent"), secs(1));
        e.apply(StatusInput::ForegroundShell(true), secs(2));
        e.apply(StatusInput::Seen, secs(3));
        e.apply(StatusInput::ForegroundShell(false), secs(4));
        assert!(e.apply(StatusInput::Bell, secs(5)));
        assert_eq!(e.status(), Status::NeedsYou);
        assert_eq!(e.title(), None);
        assert_eq!(e.app(), None);
    }

    #[test]
    fn a_later_program_is_not_silenced_by_an_unseen_result() {
        for via_prompt in [false, true] {
            let mut e = engine();
            e.apply(StatusInput::ForegroundShell(false), secs(0));
            e.apply(full_report(ReportState::Done, None, "X", "agent"), secs(1));
            e.apply(
                if via_prompt {
                    prompt()
                } else {
                    StatusInput::ForegroundShell(true)
                },
                secs(2),
            );
            assert_eq!(e.status(), Status::Done);
            e.apply(StatusInput::ForegroundShell(false), secs(3));
            assert!(e.apply(StatusInput::Bell, secs(4)));
            assert_eq!(e.status(), Status::NeedsYou);
            assert_eq!(e.title(), None);
            assert_eq!(e.app(), None);
            e.apply(StatusInput::UserInput, secs(5));
            assert!(e.apply(StatusInput::Notification("n".into()), secs(6)));
            e.apply(StatusInput::UserInput, secs(7));
            assert_eq!(e.status(), Status::Done);
            assert!(e.apply(StatusInput::Seen, secs(8)));
            assert_eq!(e.status(), Status::Idle);
            assert!(e.records.is_empty());
        }
    }

    #[test]
    fn an_idle_record_goes_when_the_shell_returns() {
        for via_prompt in [false, true] {
            let mut e = engine();
            e.apply(StatusInput::ForegroundShell(false), secs(0));
            e.apply(full_report(ReportState::Idle, None, "X", "agent"), secs(1));
            assert_eq!(e.title(), Some("X"));
            e.apply(
                if via_prompt {
                    prompt()
                } else {
                    StatusInput::ForegroundShell(true)
                },
                secs(2),
            );
            assert_eq!(e.title(), None);
            assert_eq!(e.app(), None);
            assert!(e.records.is_empty());
        }
    }

    #[test]
    fn a_title_the_shells_return_drops_counts_as_a_change() {
        for via_prompt in [false, true] {
            for state in [ReportState::Idle, ReportState::Done] {
                let mut e = engine();
                e.apply(StatusInput::ForegroundShell(false), secs(0));
                e.apply(full_report(state, None, "X", "agent"), secs(1));
                let changed = e.apply(
                    if via_prompt {
                        prompt()
                    } else {
                        StatusInput::ForegroundShell(true)
                    },
                    secs(2),
                );
                assert!(changed, "{state:?} via_prompt={via_prompt}");
                assert_eq!(e.title(), None);
            }
        }
    }

    #[test]
    fn a_report_over_a_result_is_a_live_record_again() {
        let mut e = engine();
        e.apply(StatusInput::ForegroundShell(false), secs(0));
        e.apply(full_report(ReportState::Done, None, "X", "agent"), secs(1));
        e.apply(StatusInput::ForegroundShell(true), secs(2));
        assert_eq!(e.title(), None);
        e.apply(StatusInput::ForegroundShell(false), secs(3));
        e.apply(
            full_report(ReportState::Working, None, "Y", "agent2"),
            secs(4),
        );
        assert_eq!(e.title(), Some("Y"));
        assert_eq!(e.app(), Some("agent2"));
        assert!(!e.apply(StatusInput::Bell, secs(5)));
        // Seen with a program in the foreground does not remove a live record.
        e.apply(full_report(ReportState::Done, None, "Z", "a"), secs(6));
        e.apply(StatusInput::Seen, secs(7));
        assert_eq!(e.status(), Status::Idle);
        assert_eq!(e.title(), Some("Z"));
    }

    #[test]
    fn a_result_keeps_its_message_until_seen_and_a_child_carries_no_app() {
        let mut e = engine();
        e.apply(StatusInput::ForegroundShell(false), secs(0));
        let mut r = report(ReportState::Error, Some("a/b"));
        r.app = Some("child".into());
        r.msg = Some("boom".into());
        e.apply(StatusInput::Report(r), secs(1));
        assert_eq!(e.app(), Some("child"));
        e.apply(StatusInput::ForegroundShell(true), secs(2));
        assert_eq!(e.app(), None);
        assert_eq!(e.status(), Status::Failed);
        assert_eq!(e.message(), Some("boom"));
        assert!(e.apply(StatusInput::Seen, secs(3)));
        assert_eq!(e.message(), None);
        assert_eq!(e.status(), Status::Idle);
    }

    #[test]
    fn a_status_printed_at_the_prompt_is_kept_until_the_shells_next_return() {
        for via_prompt in [false, true] {
            let mut e = engine();
            e.apply(full_report(ReportState::Done, None, "X", "agent"), secs(1));
            assert_eq!(e.title(), Some("X"));
            assert_eq!(e.status(), Status::Done);
            e.apply(StatusInput::Output, secs(2));
            assert_eq!(e.title(), Some("X"));
            e.apply(StatusInput::ForegroundShell(false), secs(3));
            assert!(!e.apply(StatusInput::Bell, secs(4)));
            e.apply(
                if via_prompt {
                    prompt()
                } else {
                    StatusInput::ForegroundShell(true)
                },
                secs(5),
            );
            assert_eq!(e.title(), None);
            assert_eq!(e.status(), Status::Done);
        }
        // Seen with the shell in the foreground removes a Done record.
        let mut e = engine();
        e.apply(full_report(ReportState::Done, None, "X", "agent"), secs(1));
        assert!(e.apply(StatusInput::Seen, secs(2)));
        assert!(e.records.is_empty());
    }

    #[test]
    fn record_cap_evicts_least_recently_updated() {
        let mut e = engine();
        for i in 0..=MAX_RECORDS {
            rep(&mut e, ReportState::Working, Some(&format!("id{i}")));
        }
        assert_eq!(e.records.len(), MAX_RECORDS);
        assert!(e.records.iter().all(|r| r.id.as_deref() != Some("id0")));
        assert!(e.records.iter().any(|r| r.id.as_deref() == Some("id1")));
    }

    #[test]
    fn shell_foreground_drops_working_and_blocked_keeps_done() {
        for via_prompt in [false, true] {
            let drop_it = |e: &mut StatusEngine| {
                let input = if via_prompt {
                    prompt()
                } else {
                    StatusInput::ForegroundShell(true)
                };
                e.apply(input, secs(1));
            };
            let mut e = engine();
            rep(&mut e, ReportState::Working, None);
            drop_it(&mut e);
            assert_eq!(e.status(), Status::Idle);
            let mut e = engine();
            rep(&mut e, ReportState::Blocked, Some("p"));
            drop_it(&mut e);
            assert_eq!(e.status(), Status::Idle);
            let mut e = engine();
            rep(&mut e, ReportState::Done, None);
            drop_it(&mut e);
            assert_eq!(e.status(), Status::Done);
        }
    }

    #[test]
    fn seen_clears_done_failed_new_output_but_not_blocked() {
        let mut e = engine();
        rep(&mut e, ReportState::Done, Some("a"));
        rep(&mut e, ReportState::Error, Some("b"));
        e.apply(StatusInput::Visible(false), secs(0));
        e.apply(StatusInput::Output, secs(0));
        assert_eq!(e.status(), Status::Failed);
        assert!(e.apply(StatusInput::Seen, secs(1)));
        assert_eq!(e.status(), Status::Idle);
        rep(&mut e, ReportState::Blocked, Some("c"));
        e.apply(StatusInput::Seen, secs(2));
        assert_eq!(e.status(), Status::NeedsYou);
    }

    #[test]
    fn long_command_becomes_working_then_done_or_failed() {
        for (exit, want) in [
            (Some(0), Status::Done),
            (Some(2), Status::Failed),
            (None, Status::Done),
        ] {
            let mut e = engine();
            e.apply(StatusInput::ForegroundShell(true), secs(0));
            e.apply(started(), secs(0));
            e.apply(
                StatusInput::ForegroundShell(false),
                Duration::from_millis(500),
            );
            assert_eq!(e.next_deadline(), Some(secs(10)));
            assert!(!e.tick(secs(9)));
            assert_eq!(e.status(), Status::Idle);
            assert!(e.tick(secs(10)));
            assert_eq!(e.status(), Status::Working);
            assert!(e.apply(finished(exit), secs(12)));
            assert_eq!(e.status(), want, "{exit:?}");
        }
    }

    #[test]
    fn command_without_foreground_program_never_works() {
        let mut e = engine();
        e.apply(StatusInput::ForegroundShell(true), secs(0));
        e.apply(started(), secs(0));
        assert_eq!(e.next_deadline(), None);
        assert!(!e.tick(secs(60)));
        assert_eq!(e.status(), Status::Idle);
        assert!(e.apply(StatusInput::ForegroundShell(false), secs(70)));
        assert_eq!(e.status(), Status::Working);
        // Finished while no program was ever seen leaves nothing.
        let mut e = engine();
        e.apply(started(), secs(0));
        e.apply(finished(Some(0)), secs(60));
        assert_eq!(e.status(), Status::Idle);
    }

    #[test]
    fn short_command_leaves_no_status() {
        let mut e = engine();
        e.apply(started(), secs(0));
        e.apply(StatusInput::ForegroundShell(false), secs(1));
        e.apply(finished(Some(1)), secs(3));
        assert_eq!(e.status(), Status::Idle);
    }

    #[test]
    fn busy_then_quiet_is_gone_quiet() {
        let mut e = engine();
        e.apply(StatusInput::ForegroundShell(false), secs(0));
        for s in 0..=3 {
            e.apply(StatusInput::Output, secs(s));
        }
        assert_eq!(e.next_deadline(), Some(secs(33)));
        assert!(!e.tick(secs(32)));
        assert!(e.tick(secs(33)));
        assert_eq!(e.status(), Status::GoneQuiet);
        assert!(e.apply(StatusInput::Output, secs(34)));
        assert_eq!(e.status(), Status::Idle);

        let mut e = engine();
        e.apply(StatusInput::ForegroundShell(false), secs(0));
        e.apply(StatusInput::Output, secs(0));
        e.tick(secs(40));
        assert_eq!(e.status(), Status::Idle);

        let mut e = engine();
        for s in 0..=3 {
            e.apply(StatusInput::Output, secs(s));
        }
        e.tick(secs(100));
        assert_eq!(e.status(), Status::Idle);

        let mut e = engine();
        e.apply(StatusInput::ForegroundShell(false), secs(0));
        for s in 0..=3 {
            e.apply(StatusInput::Output, secs(s));
        }
        e.tick(secs(33));
        assert!(e.apply(StatusInput::UserInput, secs(34)));
        assert_eq!(e.status(), Status::Idle);
    }

    #[test]
    fn output_while_hidden_is_new_output() {
        let mut e = engine();
        e.apply(StatusInput::Visible(false), secs(0));
        assert!(e.apply(StatusInput::Output, secs(1)));
        assert_eq!(e.status(), Status::NewOutput);
        assert!(e.apply(StatusInput::Seen, secs(2)));
        assert_eq!(e.status(), Status::Idle);

        let mut e = engine();
        e.apply(StatusInput::Visible(true), secs(0));
        assert!(!e.apply(StatusInput::Output, secs(1)));
        assert_eq!(e.status(), Status::Idle);
    }

    #[test]
    fn notification_and_bell_need_a_program_and_no_7501() {
        let mut e = engine();
        e.apply(StatusInput::ForegroundShell(true), secs(0));
        assert!(!e.apply(StatusInput::Bell, secs(1)));
        assert_eq!(e.status(), Status::Idle);

        e.apply(StatusInput::ForegroundShell(false), secs(2));
        assert!(e.apply(StatusInput::Bell, secs(3)));
        assert_eq!(e.status(), Status::NeedsYou);
        assert!(e.apply(StatusInput::UserInput, secs(4)));
        assert_eq!(e.status(), Status::Idle);

        assert!(e.apply(StatusInput::Notification("t: b".into()), secs(5)));
        assert_eq!(e.status(), Status::NeedsYou);
        assert_eq!(e.message(), Some("t: b"));
        e.apply(StatusInput::UserInput, secs(6));
        assert_eq!(e.message(), None);

        let mut e = engine();
        e.apply(StatusInput::ForegroundShell(false), secs(0));
        rep(&mut e, ReportState::Idle, Some("x"));
        assert!(!e.apply(StatusInput::Bell, secs(1)));
        assert!(!e.apply(StatusInput::Notification("n".into()), secs(1)));
        assert_eq!(e.status(), Status::Idle);
    }

    #[test]
    fn bell_works_again_once_records_are_cleared() {
        let mut e = engine();
        e.apply(StatusInput::ForegroundShell(false), secs(0));
        rep(&mut e, ReportState::Working, Some("x"));
        assert!(!e.apply(StatusInput::Bell, secs(1)));
        assert_eq!(e.status(), Status::Working);
        rep(&mut e, ReportState::Clear, None);
        assert!(e.apply(StatusInput::Bell, secs(2)));
        assert_eq!(e.status(), Status::NeedsYou);
    }

    #[test]
    fn next_deadline_is_earliest_pending_timer() {
        let mut e = engine();
        assert_eq!(e.next_deadline(), None);
        e.apply(StatusInput::ForegroundShell(false), secs(0));
        for s in 0..=3 {
            e.apply(StatusInput::Output, secs(s));
        }
        assert_eq!(e.next_deadline(), Some(secs(33)));
        e.apply(started(), secs(4));
        assert_eq!(e.next_deadline(), Some(secs(33)));
        e.apply(StatusInput::ForegroundShell(false), secs(4));
        assert_eq!(e.next_deadline(), Some(secs(14)));
        e.tick(secs(14));
        assert_eq!(e.next_deadline(), Some(secs(33)));
    }
}
