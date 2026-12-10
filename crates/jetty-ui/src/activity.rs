//! The activity panel's model (pure, tested): each terminal's list of the
//! agent's shell commands as the server sends them, which rows are expanded
//! and their fetched output, the text a row shows, and whether a terminal's
//! panel is open in this window.

use std::collections::{HashMap, VecDeque};
use std::hash::BuildHasher;

use jetty_protocol::{
    ActivityEntryView, ClientMsg, EntryStateView, ServerMsg, TerminalId, TerminalView,
};

/// Most entries a panel keeps, as many as the server keeps; past it the
/// oldest go first.
pub const MAX_ENTRIES: usize = 500;

/// Longest command a row shows, in characters (an ellipsis marks the cut).
const MAX_COMMAND_CHARS: usize = 200;

/// An entry's output as this window has it.
#[derive(Debug)]
enum Output {
    /// Not asked for (or dropped when the entry changed).
    None,
    /// Asked for; the answer is on its way.
    Requested,
    /// The server's answer.
    Fetched {
        /// The output text.
        text: String,
        /// Whether the server cut it short.
        truncated: bool,
        /// This answer's number (see [`OutputView::fetch`]).
        fetch: u64,
    },
}

/// One entry, the text its row shows, and its local state.
#[derive(Debug)]
struct Row {
    entry: ActivityEntryView,
    /// [`RowText::command`], computed when the entry arrives or changes.
    command: String,
    /// An ended entry's [`RowText::duration`]; empty while it runs.
    duration: String,
    expanded: bool,
    output: Output,
}

impl Row {
    fn new(entry: &ActivityEntryView) -> Self {
        Self {
            command: command_text(&entry.command),
            duration: ended_duration(entry),
            entry: entry.clone(),
            expanded: false,
            output: Output::None,
        }
    }
}

/// A fetched output as the panel draws it.
#[derive(Clone, Copy, Debug)]
pub struct OutputView<'a> {
    /// The output text.
    pub text: &'a str,
    /// Whether the server cut it short.
    pub truncated: bool,
    /// A number no other answer of this panel has, so a view can tell a new
    /// answer from the one it laid out.
    pub fetch: u64,
}

/// A row as the panel draws it.
#[derive(Clone, Copy, Debug)]
pub struct RowView<'a> {
    /// The entry.
    pub entry: &'a ActivityEntryView,
    /// The command as the row shows it ([`RowText::command`]).
    pub command: &'a str,
    /// An ended entry's duration ([`RowText::duration`]); empty while it
    /// runs (see [`running_duration`]).
    pub duration: &'a str,
    /// Whether its output is shown.
    pub expanded: bool,
    /// Its fetched output; `None` while it has not arrived.
    pub output: Option<OutputView<'a>>,
}

/// One terminal's activity panel: its entries in arrival order (oldest
/// first), which are expanded, and the output fetched for them.
#[derive(Debug)]
pub struct ActivityPanel {
    term: TerminalId,
    rows: VecDeque<Row>,
    /// Expanded entries that changed and whose output is asked for again.
    refetch: Vec<u64>,
    /// Answers taken so far, numbering each.
    fetches: u64,
}

impl ActivityPanel {
    /// An empty panel for `term`.
    #[must_use]
    pub fn new(term: TerminalId) -> Self {
        Self {
            term,
            rows: VecDeque::new(),
            refetch: Vec::new(),
            fetches: 0,
        }
    }

    /// Takes this terminal's `Activity` (a reset empties the list first;
    /// each entry replaces the one with its id, or is appended) and
    /// `ActivityOutput` (kept only for an entry whose output was asked for).
    /// Other messages, and other terminals' messages, change nothing.
    ///
    /// An entry that changes drops its fetched output; while it is expanded
    /// its output is asked for again (see [`ActivityPanel::take_requests`]).
    pub fn apply(&mut self, msg: &ServerMsg) {
        match msg {
            ServerMsg::Activity {
                term,
                reset,
                entries,
            } if *term == self.term => {
                if *reset {
                    self.rows.clear();
                    self.refetch.clear();
                }
                for e in entries {
                    self.upsert(e);
                }
                let excess = self.rows.len().saturating_sub(MAX_ENTRIES);
                self.rows.drain(..excess);
            }
            ServerMsg::ActivityOutput {
                term,
                entry,
                text,
                truncated,
            } if *term == self.term => {
                let fetch = self.fetches + 1;
                if let Some(row) = self.row_mut(*entry)
                    && matches!(row.output, Output::Requested)
                {
                    row.output = Output::Fetched {
                        text: text.clone(),
                        truncated: *truncated,
                        fetch,
                    };
                    self.fetches = fetch;
                }
            }
            _ => {}
        }
    }

    fn upsert(&mut self, e: &ActivityEntryView) {
        let Some(row) = self.rows.iter_mut().rev().find(|r| r.entry.id == e.id) else {
            self.rows.push_back(Row::new(e));
            return;
        };
        let changed = row.entry.state != e.state
            || row.entry.output_bytes != e.output_bytes
            || row.entry.output_truncated != e.output_truncated;
        if changed {
            row.output = if row.expanded {
                self.refetch.push(e.id);
                Output::Requested
            } else {
                Output::None
            };
        }
        if row.entry.command != e.command {
            row.command = command_text(&e.command);
        }
        row.duration = ended_duration(e);
        row.entry.clone_from(e);
    }

    fn row_mut(&mut self, id: u64) -> Option<&mut Row> {
        self.rows.iter_mut().rev().find(|r| r.entry.id == id)
    }

    /// The `ActivityOutput` requests [`ActivityPanel::apply`] queued for
    /// expanded entries that changed.
    pub fn take_requests(&mut self) -> impl Iterator<Item = ClientMsg> + '_ {
        let term = self.term;
        self.refetch
            .drain(..)
            .map(move |entry| ClientMsg::ActivityOutput { term, entry })
    }

    /// The entries, oldest first.
    pub fn entries(&self) -> impl ExactSizeIterator<Item = &ActivityEntryView> {
        self.rows.iter().map(|r| &r.entry)
    }

    /// The rows as drawn, oldest first.
    pub fn rows(&self) -> impl ExactSizeIterator<Item = RowView<'_>> {
        self.rows.iter().map(|r| RowView {
            entry: &r.entry,
            command: &r.command,
            duration: &r.duration,
            expanded: r.expanded,
            output: match &r.output {
                Output::Fetched {
                    text,
                    truncated,
                    fetch,
                } => Some(OutputView {
                    text,
                    truncated: *truncated,
                    fetch: *fetch,
                }),
                Output::None | Output::Requested => None,
            },
        })
    }

    /// Whether entry `id`'s output is shown.
    #[must_use]
    pub fn is_expanded(&self, id: u64) -> bool {
        self.rows.iter().any(|r| r.entry.id == id && r.expanded)
    }

    /// Expands or collapses entry `id`. Expanding returns the request for
    /// its output; collapsing lets go of the output (an answer still on its
    /// way is dropped), so the window holds output only for expanded
    /// entries. An unknown id toggles nothing.
    pub fn toggle(&mut self, id: u64) -> Option<ClientMsg> {
        let term = self.term;
        let row = self.row_mut(id)?;
        row.expanded = !row.expanded;
        if row.expanded {
            row.output = Output::Requested;
            Some(ClientMsg::ActivityOutput { term, entry: id })
        } else {
            row.output = Output::None;
            None
        }
    }

    /// Entry `id`'s fetched output, once it has arrived.
    #[must_use]
    pub fn output(&self, id: u64) -> Option<&str> {
        self.rows
            .iter()
            .find(|r| r.entry.id == id)
            .and_then(|r| match &r.output {
                Output::Fetched { text, .. } => Some(text.as_str()),
                Output::None | Output::Requested => None,
            })
    }

    /// Whether any entry is still running.
    #[must_use]
    pub fn has_running(&self) -> bool {
        self.rows
            .iter()
            .any(|r| r.entry.state == EntryStateView::Running)
    }
}

/// What a row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowText {
    /// ✓ passed, ✗ failed, ⋯ running, ■ interrupted.
    pub mark: char,
    /// The command's first line, cut at 200 characters; an ellipsis marks
    /// a cut or further lines.
    pub command: String,
    /// How long it ran ("0.1s", "4.2s", "1m 03s", "1h 02m"); while running,
    /// the time so far ("12s (running)", or "(running)" with no start time);
    /// empty when an ended entry has no duration.
    pub duration: String,
}

/// The text of entry `e`'s row; `now_unix_ms` (wall-clock milliseconds since
/// the Unix epoch) times a running entry.
#[must_use]
pub fn row_text(e: &ActivityEntryView, now_unix_ms: u64) -> RowText {
    let mark = match e.state {
        EntryStateView::Passed => '✓',
        EntryStateView::Failed { .. } => '✗',
        EntryStateView::Interrupted => '■',
        _ => '⋯',
    };
    let duration = if e.state == EntryStateView::Running {
        running_duration(e, now_unix_ms)
    } else {
        ended_duration(e)
    };
    RowText {
        mark,
        command: command_text(&e.command),
        duration,
    }
}

/// A running entry's time so far at `now_unix_ms`: "12s (running)", or
/// "(running)" with no start time.
#[must_use]
pub fn running_duration(e: &ActivityEntryView, now_unix_ms: u64) -> String {
    e.started_unix_ms.map_or_else(
        || "(running)".to_owned(),
        |start| {
            let secs = now_unix_ms.saturating_sub(start) / 1000;
            let so_far = if secs < 60 {
                format!("{secs}s")
            } else {
                long_duration(secs)
            };
            format!("{so_far} (running)")
        },
    )
}

/// An ended entry's duration; empty while it runs or with none.
fn ended_duration(e: &ActivityEntryView) -> String {
    match (e.state, e.duration_ms) {
        (EntryStateView::Running, _) | (_, None) => String::new(),
        (_, Some(ms)) => duration_text(ms),
    }
}

/// "4.2s" under a minute (rounded to tenths), else [`long_duration`].
fn duration_text(ms: u64) -> String {
    let tenths = ms.saturating_add(50) / 100;
    if tenths < 600 {
        format!("{}.{}s", tenths / 10, tenths % 10)
    } else {
        long_duration(ms.saturating_add(500) / 1000)
    }
}

/// "1m 03s" under an hour, else "1h 02m".
fn long_duration(secs: u64) -> String {
    if secs < 3600 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        let mins = secs / 60;
        format!("{}h {:02}m", mins / 60, mins % 60)
    }
}

/// The first non-blank line of `command`, cut at [`MAX_COMMAND_CHARS`],
/// with an ellipsis for a cut or further lines.
fn command_text(command: &str) -> String {
    let mut lines = command.trim().lines();
    let first = lines.next().unwrap_or_default().trim_end();
    let mut out: String = first.chars().take(MAX_COMMAND_CHARS).collect();
    if lines.next().is_some() || first.chars().nth(MAX_COMMAND_CHARS).is_some() {
        out.push('…');
    }
    out
}

/// Which terminals' panels are open in this window. A terminal with a
/// detected agent follows one choice for every agent terminal,
/// `open_for_agents` (default off, so a panel never opens by itself
/// mid-turn): its panel is open when that is set and it has at least one
/// activity entry (an agent found only by its status app has no activity
/// source, and an empty panel would only take width from the terminal).
/// Toggling an agent's panel changes that choice, which the caller saves
/// to the settings, so it holds in every window and after a reattach. A
/// terminal without an agent opens its panel for itself only, while it stays
/// in this window.
#[derive(Debug, Default)]
pub struct PanelOpen {
    overrides: HashMap<TerminalId, bool>,
}

impl PanelOpen {
    /// Whether `term`'s panel is open; `terminals` are the window's
    /// terminal views (the agent detection), `panels` its activity panels.
    #[must_use]
    pub fn is_open<S: BuildHasher, P: BuildHasher>(
        &self,
        term: TerminalId,
        terminals: &HashMap<TerminalId, TerminalView, S>,
        panels: &HashMap<TerminalId, ActivityPanel, P>,
        open_for_agents: bool,
    ) -> bool {
        if has_agent(term, terminals) {
            return open_for_agents && commands(term, panels) > 0;
        }
        self.overrides.get(&term).copied().unwrap_or(false)
    }

    /// Opens a closed panel or closes an open one. For a terminal with an
    /// agent, returns the new `open_for_agents` for the caller to set and
    /// save; for any other, opens or closes its own panel and returns `None`.
    #[must_use]
    pub fn toggle<S: BuildHasher, P: BuildHasher>(
        &mut self,
        term: TerminalId,
        terminals: &HashMap<TerminalId, TerminalView, S>,
        panels: &HashMap<TerminalId, ActivityPanel, P>,
        open_for_agents: bool,
    ) -> Option<bool> {
        let open = self.is_open(term, terminals, panels, open_for_agents);
        if has_agent(term, terminals) {
            return Some(!open);
        }
        self.overrides.insert(term, !open);
        None
    }

    /// Forgets the toggles of terminals that left the window.
    pub fn retain(&mut self, live: impl Fn(TerminalId) -> bool) {
        self.overrides.retain(|t, _| live(*t));
    }
}

/// Whether `term` has a detected agent.
fn has_agent<S: BuildHasher>(
    term: TerminalId,
    terminals: &HashMap<TerminalId, TerminalView, S>,
) -> bool {
    terminals.get(&term).is_some_and(|v| v.agent.is_some())
}

/// How many commands `term`'s panel lists (its activity entries).
#[must_use]
pub fn commands<P: BuildHasher>(
    term: TerminalId,
    panels: &HashMap<TerminalId, ActivityPanel, P>,
) -> usize {
    panels.get(&term).map_or(0, |p| p.entries().len())
}

/// The pill that opens a closed agent panel: "1 command", "N commands".
#[must_use]
pub fn commands_pill(n: usize) -> String {
    if n == 1 {
        "1 command".to_owned()
    } else {
        format!("{n} commands")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_protocol::{AgentView, EntryStateView, TerminalView};

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    fn entry(id: u64, command: &str, state: EntryStateView) -> ActivityEntryView {
        let mut e = ActivityEntryView::default();
        e.id = id;
        e.command = command.into();
        e.state = state;
        e
    }

    fn activity(term: u64, reset: bool, entries: Vec<ActivityEntryView>) -> ServerMsg {
        ServerMsg::Activity {
            term: t(term),
            reset,
            entries,
        }
    }

    fn ids(p: &ActivityPanel) -> Vec<(u64, &str)> {
        p.entries().map(|e| (e.id, e.command.as_str())).collect()
    }

    #[test]
    fn the_pill_counts_commands() {
        assert_eq!(commands_pill(1), "1 command");
        assert_eq!(commands_pill(3), "3 commands");
    }

    #[test]
    fn activity_upsert_reset_and_order() {
        let mut p = ActivityPanel::new(t(1));
        p.apply(&activity(
            1,
            true,
            vec![
                entry(1, "ls", EntryStateView::Passed),
                entry(2, "cargo test", EntryStateView::Running),
            ],
        ));
        assert_eq!(ids(&p), [(1, "ls"), (2, "cargo test")]);
        assert!(p.has_running());

        // Upserts replace in place and append new ids at the end.
        p.apply(&activity(
            1,
            false,
            vec![
                entry(3, "git status", EntryStateView::Passed),
                entry(2, "cargo test", EntryStateView::Failed { exit: Some(1) }),
            ],
        ));
        assert_eq!(ids(&p), [(1, "ls"), (2, "cargo test"), (3, "git status")]);
        assert_eq!(
            p.entries().nth(1).map(|e| e.state),
            Some(EntryStateView::Failed { exit: Some(1) })
        );
        assert!(!p.has_running());

        // Another terminal's message and other messages change nothing.
        p.apply(&activity(
            2,
            true,
            vec![entry(9, "x", EntryStateView::Running)],
        ));
        p.apply(&ServerMsg::Notice { text: "n".into() });
        assert_eq!(ids(&p).len(), 3);

        // A reset replaces the list.
        p.apply(&activity(
            1,
            true,
            vec![entry(7, "make", EntryStateView::Running)],
        ));
        assert_eq!(ids(&p), [(7, "make")]);
        p.apply(&activity(1, true, Vec::new()));
        assert_eq!(p.entries().len(), 0);

        // The oldest entries go past the cap.
        let many = (0..MAX_ENTRIES as u64 + 5)
            .map(|i| entry(i, "c", EntryStateView::Passed))
            .collect();
        p.apply(&activity(1, false, many));
        assert_eq!(p.entries().len(), MAX_ENTRIES);
        assert_eq!(p.entries().next().map(|e| e.id), Some(5));
    }

    fn output(term: u64, entry: u64, text: &str) -> ServerMsg {
        ServerMsg::ActivityOutput {
            term: t(term),
            entry,
            text: text.into(),
            truncated: false,
        }
    }

    #[test]
    fn toggle_requests_output_once() {
        let mut p = ActivityPanel::new(t(4));
        p.apply(&activity(
            4,
            true,
            vec![
                entry(1, "ls", EntryStateView::Passed),
                entry(2, "make", EntryStateView::Running),
            ],
        ));
        let ask = ClientMsg::ActivityOutput {
            term: t(4),
            entry: 1,
        };
        assert_eq!(p.toggle(1), Some(ask.clone()));
        assert!(p.is_expanded(1));
        assert_eq!(p.output(1), None);
        // Other entries changing ask nothing more for it.
        p.apply(&activity(
            4,
            false,
            vec![entry(3, "pwd", EntryStateView::Passed)],
        ));
        assert_eq!(p.take_requests().count(), 0);
        // An answer for another terminal, or for an entry never asked for,
        // is not taken.
        p.apply(&output(5, 1, "other"));
        p.apply(&output(4, 2, "unasked"));
        assert_eq!(p.output(1), None);
        assert_eq!(p.output(2), None);
        p.apply(&output(4, 1, "a\nb"));
        assert_eq!(p.output(1), Some("a\nb"));
        // The same answer again (or a late duplicate) is not taken twice.
        p.apply(&output(4, 1, "late"));
        assert_eq!(p.output(1), Some("a\nb"));
        // An unknown entry toggles nothing.
        assert_eq!(p.toggle(99), None);
        assert_eq!(p.take_requests().count(), 0);

        // An expanded entry that changes (here: it finished) is asked for
        // again; a collapsed one only drops its stale output.
        assert_eq!(
            p.toggle(2),
            Some(ClientMsg::ActivityOutput {
                term: t(4),
                entry: 2
            })
        );
        p.apply(&output(4, 2, "partial"));
        let mut done = entry(2, "make", EntryStateView::Passed);
        done.output_bytes = 9;
        p.apply(&activity(4, false, vec![done.clone()]));
        assert_eq!(p.output(2), None);
        let again: Vec<_> = p.take_requests().collect();
        assert_eq!(
            again,
            [ClientMsg::ActivityOutput {
                term: t(4),
                entry: 2
            }]
        );
        assert_eq!(p.take_requests().count(), 0);
        // The same entry again is no change.
        p.apply(&output(4, 2, "finished"));
        p.apply(&activity(4, false, vec![done]));
        assert_eq!(p.output(2), Some("finished"));
        assert_eq!(p.take_requests().count(), 0);
    }

    #[test]
    fn collapse_drops_output() {
        let mut p = ActivityPanel::new(t(4));
        p.apply(&activity(
            4,
            true,
            vec![entry(1, "ls", EntryStateView::Passed)],
        ));
        let ask = Some(ClientMsg::ActivityOutput {
            term: t(4),
            entry: 1,
        });
        assert_eq!(p.toggle(1), ask);
        p.apply(&output(4, 1, "first"));
        let first = p.rows().next().and_then(|r| r.output).map(|o| o.fetch);
        assert_eq!(p.output(1), Some("first"));
        // Collapsing lets go of the output; expanding asks again.
        assert_eq!(p.toggle(1), None);
        assert_eq!(p.output(1), None);
        assert_eq!(p.toggle(1), ask);
        p.apply(&output(4, 1, "second"));
        assert_eq!(p.output(1), Some("second"));
        // Each fetch is numbered, so a view can tell a new answer apart.
        let second = p.rows().next().and_then(|r| r.output).map(|o| o.fetch);
        assert!(first.is_some() && second.is_some() && first != second);
        // Collapsed while the answer is on its way: the answer is dropped.
        assert_eq!(p.toggle(1), None);
        assert_eq!(p.toggle(1), ask);
        assert_eq!(p.toggle(1), None);
        p.apply(&output(4, 1, "late"));
        assert_eq!(p.output(1), None);
    }

    #[test]
    fn rows_carry_precomputed_text() {
        let mut p = ActivityPanel::new(t(1));
        let mut done = entry(1, "cargo build\ncargo test", EntryStateView::Passed);
        done.duration_ms = Some(4200);
        let mut running = entry(2, "make", EntryStateView::Running);
        running.started_unix_ms = Some(1_000);
        p.apply(&activity(1, true, vec![done, running.clone()]));
        let rows: Vec<_> = p.rows().map(|r| (r.command, r.duration)).collect();
        // A running entry's time so far is the view's to format each frame.
        assert_eq!(rows, [("cargo build…", "4.2s"), ("make", "")]);
        running.state = EntryStateView::Failed { exit: Some(2) };
        running.duration_ms = Some(63_000);
        running.command = "make all".into();
        p.apply(&activity(1, false, vec![running]));
        let last = p.rows().last().map(|r| (r.command, r.duration));
        assert_eq!(last, Some(("make all", "1m 03s")));
    }

    #[test]
    fn row_text_marks_and_durations() {
        let mut e = entry(1, "cargo test", EntryStateView::Passed);
        e.duration_ms = Some(4200);
        let r = row_text(&e, 0);
        assert_eq!((r.mark, r.command.as_str()), ('✓', "cargo test"));
        assert_eq!(r.duration, "4.2s");
        e.duration_ms = Some(63_000);
        assert_eq!(row_text(&e, 0).duration, "1m 03s");
        e.duration_ms = Some(100);
        assert_eq!(row_text(&e, 0).duration, "0.1s");
        e.duration_ms = Some(59_990);
        assert_eq!(row_text(&e, 0).duration, "1m 00s");
        e.duration_ms = Some(3_723_000);
        assert_eq!(row_text(&e, 0).duration, "1h 02m");
        e.duration_ms = None;
        assert_eq!(row_text(&e, 0).duration, "");

        e.state = EntryStateView::Failed { exit: Some(2) };
        assert_eq!(row_text(&e, 0).mark, '✗');
        e.state = EntryStateView::Failed { exit: None };
        assert_eq!(row_text(&e, 0).mark, '✗');
        e.state = EntryStateView::Interrupted;
        assert_eq!(row_text(&e, 0).mark, '■');

        // Running: the time so far when the start is known.
        e.state = EntryStateView::Running;
        e.started_unix_ms = None;
        let r = row_text(&e, 1_000_000);
        assert_eq!((r.mark, r.duration.as_str()), ('⋯', "(running)"));
        e.started_unix_ms = Some(1_000_000);
        assert_eq!(row_text(&e, 1_012_400).duration, "12s (running)");
        assert_eq!(row_text(&e, 1_063_000).duration, "1m 03s (running)");
        // A clock behind the start reads as just started.
        assert_eq!(row_text(&e, 999_000).duration, "0s (running)");

        // The first line only, cut at 200 characters.
        e.command = "cargo build\ncargo test".into();
        assert_eq!(row_text(&e, 0).command, "cargo build…");
        e.command = "\n  echo hi\r\n".into();
        assert_eq!(row_text(&e, 0).command, "echo hi");
        e.command = "é".repeat(250);
        let c = row_text(&e, 0).command;
        assert_eq!(c.chars().count(), 201);
        assert!(c.ends_with('…'));
        e.command = "x".repeat(200);
        assert_eq!(row_text(&e, 0).command, "x".repeat(200));
    }

    #[test]
    fn default_open_only_for_agents_with_activity() {
        let mut terminals = HashMap::new();
        let mut agent = TerminalView::default();
        agent.id = t(1);
        agent.agent = Some(AgentView::default());
        terminals.insert(t(1), agent);
        let mut shell = TerminalView::default();
        shell.id = t(2);
        terminals.insert(t(2), shell);
        let mut panels = HashMap::new();

        let mut open = PanelOpen::default();
        // An agent with no activity yet (found by its status app
        // alone, or before its first command) gets no empty panel.
        assert!(!open.is_open(t(1), &terminals, &panels, true));
        let mut empty = ActivityPanel::new(t(1));
        empty.apply(&activity(1, true, Vec::new()));
        panels.insert(t(1), empty);
        assert!(!open.is_open(t(1), &terminals, &panels, true), "empty log");

        for term in [1, 2] {
            let mut p = ActivityPanel::new(t(term));
            p.apply(&activity(
                term,
                true,
                vec![entry(1, "ls", EntryStateView::Running)],
            ));
            panels.insert(t(term), p);
        }
        assert!(open.is_open(t(1), &terminals, &panels, true));
        assert!(!open.is_open(t(2), &terminals, &panels, true), "no agent");
        assert!(
            !open.is_open(t(3), &terminals, &panels, true),
            "unknown terminal"
        );
        assert!(!open.is_open(t(1), &terminals, &panels, false));

        // Toggling an agent's panel is the choice for every agent terminal:
        // the new value goes back to the caller, nothing is kept here.
        assert_eq!(open.toggle(t(1), &terminals, &panels, true), Some(false));
        assert_eq!(open.toggle(t(1), &terminals, &panels, false), Some(true));
        assert!(open.is_open(t(1), &terminals, &panels, true));
        assert!(!open.is_open(t(1), &terminals, &panels, false));
        // A terminal without an agent opens its own panel, in this window.
        assert_eq!(open.toggle(t(2), &terminals, &panels, true), None);
        assert!(open.is_open(t(2), &terminals, &panels, true));
        assert!(open.is_open(t(2), &terminals, &panels, false));
        assert_eq!(open.toggle(t(2), &terminals, &panels, true), None);
        assert!(!open.is_open(t(2), &terminals, &panels, true));

        // A terminal that leaves the window falls back to closed.
        assert_eq!(open.toggle(t(2), &terminals, &panels, true), None);
        open.retain(|x| x != t(2));
        assert!(!open.is_open(t(2), &terminals, &panels, true));

        // The agent ends: the panel closes by default, entries or not.
        if let Some(v) = terminals.get_mut(&t(1)) {
            v.agent = None;
        }
        assert!(!open.is_open(t(1), &terminals, &panels, true));
    }
}
