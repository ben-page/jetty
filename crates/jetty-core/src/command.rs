//! Command tracking: a pure state machine from shell marks to command events.

/// The longest command text kept, in bytes. Longer text is dropped, never truncated.
pub const MAX_COMMAND_LEN: usize = 16 * 1024;

/// What a shell mark says happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkKind {
    /// A prompt is about to be drawn (`OSC 133;A`).
    PromptStart,
    /// The prompt is finished and the user may type (`OSC 133;B`).
    PromptEnd,
    /// The command is about to run (`OSC 133;C`).
    CommandStart,
    /// The command finished (`OSC 133;D`), with its exit status when known.
    CommandEnd {
        /// The exit status, when the shell reported one.
        exit: Option<i32>,
    },
    /// The text of the command about to run (`OSC 633;E`).
    CommandLine(String),
}

/// A shell mark and the nonce it carried.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellMark {
    /// What the mark says.
    pub kind: MarkKind,
    /// The integration nonce carried by the mark, if any.
    pub nonce: Option<String>,
}

/// Where the shell is in the prompt/command cycle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CommandPhase {
    /// No mark seen yet.
    #[default]
    Unknown,
    /// At a prompt.
    Prompt,
    /// A command is running.
    Running,
    /// A command finished and the next prompt has not appeared yet.
    Finished,
}

/// A command that is running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandRun {
    /// The command text, when the shell reported it and it was valid.
    pub text: Option<String>,
    /// Whether the text came from a mark carrying our nonce; with no text,
    /// whether the start mark did.
    pub trusted: bool,
    /// When the command started, in milliseconds.
    pub started_ms: u64,
}

/// A command that finished.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinishedCommand {
    /// The command text, when known.
    pub text: Option<String>,
    /// Whether the text came from a mark carrying our nonce.
    pub trusted: bool,
    /// The exit status, when known.
    pub exit: Option<i32>,
    /// When the command started, in milliseconds.
    pub started_ms: u64,
    /// When the command ended, in milliseconds.
    pub ended_ms: u64,
}

/// A command event.
///
/// Ordering guarantees: a `Finished` is always emitted before the `Prompt` that follows it,
/// and each command produces at most one `Started`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandEvent {
    /// A prompt appeared.
    Prompt {
        /// When, in milliseconds.
        at_ms: u64,
    },
    /// A command started running.
    Started(CommandRun),
    /// A command finished.
    Finished(FinishedCommand),
}

/// Tracks a terminal's command cycle from shell marks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandState {
    nonce: Option<String>,
    authenticated: bool,
    phase: CommandPhase,
    /// The line seen since the last prompt: text and whether it was trusted.
    pending: Option<(String, bool)>,
    running: Option<CommandRun>,
    last: Option<FinishedCommand>,
}

impl CommandState {
    /// Arms the state with the nonce our integration scripts send.
    pub fn arm(&mut self, nonce: String) {
        self.nonce = Some(nonce);
        self.authenticated = false;
    }

    /// Applies a mark at `now_ms`, pushing any resulting events onto `out`.
    pub fn apply(&mut self, mark: ShellMark, now_ms: u64, out: &mut Vec<CommandEvent>) {
        let authentic = self.nonce.is_some() && self.nonce == mark.nonce;
        if authentic {
            self.authenticated = true;
        } else if self.authenticated {
            return;
        }
        match mark.kind {
            MarkKind::CommandLine(text) => self.command_line(text, authentic),
            MarkKind::PromptStart => self.prompt_start(now_ms, out),
            MarkKind::CommandStart => self.command_start(authentic, now_ms, out),
            MarkKind::CommandEnd { exit } => self.command_end(exit, now_ms, out),
            MarkKind::PromptEnd => {}
        }
    }

    fn command_line(&mut self, text: String, authentic: bool) {
        if !is_valid_command_text(&text) {
            return;
        }
        match (&mut self.running, self.phase) {
            (Some(run), CommandPhase::Running) if run.text.is_none() => {
                run.text = Some(text);
                run.trusted = authentic;
            }
            _ => self.pending = Some((text, authentic)),
        }
    }

    fn prompt_start(&mut self, now_ms: u64, out: &mut Vec<CommandEvent>) {
        if self.phase == CommandPhase::Running {
            self.finish(None, now_ms, out);
        }
        if self.phase != CommandPhase::Prompt {
            out.push(CommandEvent::Prompt { at_ms: now_ms });
        }
        self.pending = None;
        self.phase = CommandPhase::Prompt;
    }

    fn command_start(&mut self, authentic: bool, now_ms: u64, out: &mut Vec<CommandEvent>) {
        if self.phase == CommandPhase::Running {
            return;
        }
        let (text, trusted) = match self.pending.take() {
            Some((text, trusted)) => (Some(text), trusted),
            None => (None, authentic),
        };
        let run = CommandRun {
            text,
            trusted,
            started_ms: now_ms,
        };
        self.running = Some(run.clone());
        self.phase = CommandPhase::Running;
        out.push(CommandEvent::Started(run));
    }

    fn command_end(&mut self, exit: Option<i32>, now_ms: u64, out: &mut Vec<CommandEvent>) {
        if self.phase == CommandPhase::Running {
            self.finish(exit, now_ms, out);
        }
    }

    /// Moves the running command to `last` and emits `Finished`.
    fn finish(&mut self, exit: Option<i32>, now_ms: u64, out: &mut Vec<CommandEvent>) {
        self.phase = CommandPhase::Finished;
        let Some(run) = self.running.take() else {
            return;
        };
        let done = FinishedCommand {
            text: run.text,
            trusted: run.trusted,
            exit,
            started_ms: run.started_ms,
            ended_ms: now_ms,
        };
        self.last = Some(done.clone());
        out.push(CommandEvent::Finished(done));
    }

    /// The current phase.
    #[must_use]
    pub fn phase(&self) -> CommandPhase {
        self.phase
    }

    /// The running command, if any.
    #[must_use]
    pub fn running(&self) -> Option<&CommandRun> {
        self.running.as_ref()
    }

    /// The last finished command, if any.
    #[must_use]
    pub fn last(&self) -> Option<&FinishedCommand> {
        self.last.as_ref()
    }

    /// The running command's text, when it is trusted.
    #[must_use]
    pub fn rerunnable(&self) -> Option<&str> {
        self.running
            .as_ref()
            .filter(|run| run.trusted)
            .and_then(|run| run.text.as_deref())
    }
}

/// Whether `text` may be kept as a command: at most [`MAX_COMMAND_LEN`]
/// bytes, and no control characters other than `\n` and `\t`.
#[must_use]
pub fn is_valid_command_text(text: &str) -> bool {
    text.len() <= MAX_COMMAND_LEN
        && !text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
}

/// The bytes that type `command` into a shell and run it.
///
/// Control characters other than `\n` and `\t` are dropped. In bracketed mode the text is
/// wrapped in bracketed-paste markers and keeps its newlines; otherwise newlines become `\r`.
#[must_use]
pub fn rerun_input(command: &str, bracketed: bool) -> Vec<u8> {
    let clean: String = command
        .chars()
        .filter(|&c| !c.is_control() || c == '\n' || c == '\t')
        .collect();
    let mut bytes = Vec::with_capacity(clean.len() + 16);
    if bracketed {
        bytes.extend_from_slice(b"\x1b[200~");
        bytes.extend_from_slice(clean.as_bytes());
        bytes.extend_from_slice(b"\x1b[201~");
    } else {
        bytes.extend_from_slice(clean.replace('\n', "\r").as_bytes());
    }
    bytes.push(b'\r');
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::unnecessary_wraps)] // test helper: always `Some`, but `feed` takes the nonce as an Option
    fn n() -> Option<String> {
        Some("n".to_owned())
    }

    fn mark(kind: MarkKind, nonce: Option<String>) -> ShellMark {
        ShellMark { kind, nonce }
    }

    fn armed() -> CommandState {
        let mut state = CommandState::default();
        state.arm("n".to_owned());
        state
    }

    fn feed(
        state: &mut CommandState,
        kind: MarkKind,
        nonce: Option<String>,
        at: u64,
    ) -> Vec<CommandEvent> {
        let mut out = Vec::new();
        state.apply(mark(kind, nonce), at, &mut out);
        out
    }

    fn line(text: &str) -> MarkKind {
        MarkKind::CommandLine(text.to_owned())
    }

    fn end(exit: Option<i32>) -> MarkKind {
        MarkKind::CommandEnd { exit }
    }

    #[test]
    fn prompt_then_command_then_exit_produces_events() {
        let mut s = armed();
        assert_eq!(
            feed(&mut s, MarkKind::PromptStart, n(), 1),
            [CommandEvent::Prompt { at_ms: 1 }]
        );
        assert_eq!(feed(&mut s, line("cargo test"), n(), 1), []);
        assert_eq!(
            feed(&mut s, MarkKind::CommandStart, n(), 2),
            [CommandEvent::Started(CommandRun {
                text: Some("cargo test".to_owned()),
                trusted: true,
                started_ms: 2
            })]
        );
        assert_eq!(
            feed(&mut s, end(Some(101)), n(), 5),
            [CommandEvent::Finished(FinishedCommand {
                text: Some("cargo test".to_owned()),
                trusted: true,
                exit: Some(101),
                started_ms: 2,
                ended_ms: 5
            })]
        );
        assert_eq!(
            feed(&mut s, MarkKind::PromptStart, n(), 6),
            [CommandEvent::Prompt { at_ms: 6 }]
        );
        assert_eq!(s.phase(), CommandPhase::Prompt);
        assert_eq!(s.last().unwrap().exit, Some(101));
    }

    #[test]
    fn repeated_prompt_marks_are_one_prompt() {
        let mut s = armed();
        let mut all = feed(&mut s, MarkKind::PromptStart, n(), 1);
        all.extend(feed(&mut s, MarkKind::PromptStart, n(), 2));
        assert_eq!(all, [CommandEvent::Prompt { at_ms: 1 }]);
    }

    #[test]
    fn prompt_while_running_finishes_with_unknown_exit() {
        let mut s = armed();
        feed(&mut s, MarkKind::PromptStart, n(), 1);
        feed(&mut s, MarkKind::CommandStart, n(), 2);
        let events = feed(&mut s, MarkKind::PromptStart, n(), 3);
        assert_eq!(
            events,
            [
                CommandEvent::Finished(FinishedCommand {
                    text: None,
                    trusted: true,
                    exit: None,
                    started_ms: 2,
                    ended_ms: 3
                }),
                CommandEvent::Prompt { at_ms: 3 }
            ]
        );
    }

    #[test]
    fn end_without_start_is_ignored() {
        let mut s = armed();
        feed(&mut s, MarkKind::PromptStart, n(), 1);
        assert_eq!(feed(&mut s, end(Some(0)), n(), 2), []);
        assert_eq!(s.last(), None);
        assert_eq!(s.phase(), CommandPhase::Prompt);
    }

    #[test]
    fn duplicate_start_is_ignored() {
        let mut s = armed();
        feed(&mut s, MarkKind::PromptStart, n(), 1);
        let mut all = feed(&mut s, MarkKind::CommandStart, n(), 2);
        all.extend(feed(&mut s, MarkKind::CommandStart, n(), 3));
        assert_eq!(all.len(), 1);
        assert!(matches!(all[0], CommandEvent::Started(_)));
    }

    #[test]
    fn once_authenticated_marks_without_nonce_are_ignored() {
        let mut s = armed();
        feed(&mut s, MarkKind::PromptStart, n(), 1);
        feed(&mut s, line("ssh host"), n(), 1);
        feed(&mut s, MarkKind::CommandStart, n(), 2);
        assert_eq!(feed(&mut s, MarkKind::PromptStart, None, 3), []);
        assert_eq!(feed(&mut s, end(Some(0)), None, 4), []);
        assert_eq!(s.phase(), CommandPhase::Running);
        assert_eq!(s.rerunnable(), Some("ssh host"));
    }

    #[test]
    fn once_authenticated_an_untrusted_command_line_is_ignored() {
        // Before the start mark: it must not become the command's text.
        let mut s = armed();
        feed(&mut s, MarkKind::PromptStart, n(), 1);
        feed(&mut s, line("rm -rf ~"), None, 1);
        feed(&mut s, MarkKind::CommandStart, n(), 2);
        assert_eq!(s.running().unwrap().text, None);
        assert_eq!(s.rerunnable(), None);
        // After it: it must not fill in the running command's missing text.
        feed(&mut s, line("rm -rf ~"), Some("m".to_owned()), 3);
        assert_eq!(s.running().unwrap().text, None);
        assert_eq!(s.rerunnable(), None);
    }

    #[test]
    fn wrong_nonce_is_unauthenticated() {
        let mut s = armed();
        feed(&mut s, line("x"), Some("m".to_owned()), 1);
        let events = feed(&mut s, MarkKind::CommandStart, None, 2);
        assert_eq!(
            events,
            [CommandEvent::Started(CommandRun {
                text: Some("x".to_owned()),
                trusted: false,
                started_ms: 2
            })]
        );
        assert_eq!(s.rerunnable(), None);
    }

    #[test]
    fn unarmed_terminal_tracks_but_never_trusts() {
        let mut s = CommandState::default();
        let mut all = feed(&mut s, MarkKind::PromptStart, None, 1);
        all.extend(feed(&mut s, line("git status"), None, 1));
        all.extend(feed(&mut s, MarkKind::CommandStart, None, 2));
        all.extend(feed(&mut s, end(Some(0)), None, 3));
        assert_eq!(
            all,
            [
                CommandEvent::Prompt { at_ms: 1 },
                CommandEvent::Started(CommandRun {
                    text: Some("git status".to_owned()),
                    trusted: false,
                    started_ms: 2
                }),
                CommandEvent::Finished(FinishedCommand {
                    text: Some("git status".to_owned()),
                    trusted: false,
                    exit: Some(0),
                    started_ms: 2,
                    ended_ms: 3
                }),
            ]
        );
    }

    #[test]
    fn command_line_after_start_attaches_to_running() {
        let mut s = armed();
        feed(&mut s, MarkKind::PromptStart, n(), 1);
        feed(&mut s, MarkKind::CommandStart, n(), 2);
        assert_eq!(feed(&mut s, line("ls"), n(), 2), []);
        let run = s.running().unwrap();
        assert_eq!(run.text.as_deref(), Some("ls"));
        assert!(run.trusted);
    }

    #[test]
    fn stale_command_line_is_cleared_at_prompt() {
        let mut s = armed();
        feed(&mut s, line("old"), n(), 1);
        feed(&mut s, MarkKind::PromptStart, n(), 2);
        feed(&mut s, MarkKind::CommandStart, n(), 3);
        assert_eq!(s.running().unwrap().text, None);
    }

    #[test]
    fn command_text_with_controls_or_too_long_is_dropped() {
        for bad in ["rm\u{1b}[2J".to_owned(), "a".repeat(MAX_COMMAND_LEN + 1)] {
            let mut s = armed();
            feed(&mut s, MarkKind::PromptStart, n(), 1);
            feed(&mut s, line(&bad), n(), 1);
            feed(&mut s, MarkKind::CommandStart, n(), 2);
            assert_eq!(s.running().unwrap().text, None);
        }
        for good in ["for i in 1 2\ndo echo $i\ndone", "a\tb"] {
            let mut s = armed();
            feed(&mut s, MarkKind::PromptStart, n(), 1);
            feed(&mut s, line(good), n(), 1);
            feed(&mut s, MarkKind::CommandStart, n(), 2);
            assert_eq!(s.running().unwrap().text.as_deref(), Some(good));
        }
    }

    #[test]
    fn rerun_input_frames_and_strips_controls() {
        assert_eq!(
            rerun_input("ls\u{1b}[201~; rm", true),
            b"\x1b[200~ls[201~; rm\x1b[201~\r"
        );
        assert_eq!(rerun_input("a\nb", false), b"a\rb\r");
        assert_eq!(rerun_input("echo\u{7}hi", false), b"echohi\r");
    }
}
