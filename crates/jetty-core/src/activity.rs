//! A terminal's agent activity log: bounded history of the commands an agent ran.

use std::collections::VecDeque;

use crate::agent::{ActivityEvent, ActivityKey, CommandOutcome};

/// Longest command kept, in characters. 4096 chars is at most 16 KiB, the wire's command cap.
///
/// Unlike the shell tracker, which drops longer text, the log truncates: an agent's command is
/// shown, never re-run.
pub const MAX_COMMAND_CHARS: usize = 4096;

/// Identifies an entry within one log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ActivityEntryId(pub u64);

/// Where an entry stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryState {
    /// Started, not finished.
    Running,
    /// Succeeded.
    Passed,
    /// Failed, with its exit status when known.
    Failed {
        /// The exit status.
        exit: Option<i32>,
    },
    /// Stopped by the user.
    Interrupted,
}

/// One command an agent ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityEntry {
    /// The entry's id.
    pub id: ActivityEntryId,
    /// The agent's key for the command.
    pub key: ActivityKey,
    /// The command text, at most [`MAX_COMMAND_CHARS`] characters.
    pub command: String,
    /// Its state.
    pub state: EntryState,
    /// When it started, in Unix milliseconds, if known.
    pub started_unix_ms: Option<u64>,
    /// How long it ran, if both times are known.
    pub duration_ms: Option<u64>,
    /// Its output, possibly cut.
    pub output: String,
    /// Whether `output` is shorter than what the agent reported.
    pub output_truncated: bool,
}

/// Size caps for an [`ActivityLog`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActivityLimits {
    /// Most entries kept; the oldest go first.
    pub max_entries: usize,
    /// Most output bytes kept per entry.
    pub max_entry_output: usize,
    /// Most output bytes kept across all entries; the oldest outputs go first.
    pub max_total_output: usize,
}

impl Default for ActivityLimits {
    fn default() -> Self {
        Self {
            max_entries: 500,
            max_entry_output: 262_144,
            max_total_output: 8_388_608,
        }
    }
}

/// Bounded history of the commands one terminal's agent ran.
#[derive(Debug)]
pub struct ActivityLog {
    limits: ActivityLimits,
    entries: VecDeque<ActivityEntry>,
    total_output: usize,
    next_id: u64,
    generation: u64,
}

fn truncate_chars(s: &mut String, max_chars: usize) {
    if let Some((i, _)) = s.char_indices().nth(max_chars) {
        s.truncate(i);
    }
}

/// Cuts `s` to at most `max` bytes on a char boundary; true if it cut.
fn truncate_bytes(s: &mut String, max: usize) -> bool {
    if s.len() <= max {
        return false;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    true
}

impl ActivityLog {
    /// An empty log.
    #[must_use]
    pub fn new(limits: ActivityLimits) -> Self {
        Self {
            limits,
            entries: VecDeque::new(),
            total_output: 0,
            next_id: 1,
            generation: 0,
        }
    }

    /// Applies an event; returns the entry it changed, or `None` if it was dropped (a duplicate
    /// start, or a finish with no running entry for its key). Duplicate detection sees only the
    /// entries still kept.
    pub fn apply(&mut self, ev: ActivityEvent) -> Option<ActivityEntryId> {
        match ev {
            ActivityEvent::CommandStarted {
                key,
                mut command,
                at_unix_ms,
            } => {
                if self.entries.iter().rev().any(|e| e.key == key) {
                    return None;
                }
                truncate_chars(&mut command, MAX_COMMAND_CHARS);
                while self.entries.len() >= self.limits.max_entries.max(1) {
                    if let Some(old) = self.entries.pop_front() {
                        self.total_output -= old.output.len();
                    }
                }
                let id = ActivityEntryId(self.next_id);
                self.next_id += 1;
                self.entries.push_back(ActivityEntry {
                    id,
                    key,
                    command,
                    state: EntryState::Running,
                    started_unix_ms: at_unix_ms,
                    duration_ms: None,
                    output: String::new(),
                    output_truncated: false,
                });
                Some(id)
            }
            ActivityEvent::CommandFinished {
                key,
                outcome,
                mut output,
                at_unix_ms,
            } => {
                let entry = self
                    .entries
                    .iter_mut()
                    .rev()
                    .find(|e| e.key == key && e.state == EntryState::Running)?;
                entry.state = match outcome {
                    CommandOutcome::Passed => EntryState::Passed,
                    CommandOutcome::Failed { exit } => EntryState::Failed { exit },
                    CommandOutcome::Interrupted => EntryState::Interrupted,
                };
                entry.duration_ms = match (entry.started_unix_ms, at_unix_ms) {
                    (Some(s), Some(e)) => Some(e.saturating_sub(s)),
                    _ => None,
                };
                entry.output_truncated = truncate_bytes(&mut output, self.limits.max_entry_output);
                self.total_output += output.len();
                entry.output = output;
                let id = entry.id;
                self.enforce_total();
                Some(id)
            }
        }
    }

    /// Drops the oldest outputs until the total fits; the entries' headers stay.
    fn enforce_total(&mut self) {
        for e in &mut self.entries {
            if self.total_output <= self.limits.max_total_output {
                break;
            }
            if !e.output.is_empty() {
                self.total_output -= e.output.len();
                e.output = String::new();
                e.output_truncated = true;
            }
        }
    }

    /// Clears every entry and bumps [`generation`](Self::generation).
    pub fn reset(&mut self) {
        self.entries.clear();
        self.total_output = 0;
        self.generation += 1;
    }

    /// The entries, oldest first.
    pub fn entries(&self) -> impl Iterator<Item = &ActivityEntry> {
        self.entries.iter()
    }

    /// The entry with `id`, if still kept.
    #[must_use]
    pub fn get(&self, id: ActivityEntryId) -> Option<&ActivityEntry> {
        self.entries.iter().rev().find(|e| e.id == id)
    }

    /// Bumped by every [`reset`](Self::reset), so a reader can tell the log restarted.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> ActivityKey {
        ActivityKey::new(s).unwrap()
    }

    fn start(k: &str, command: &str, at: Option<u64>) -> ActivityEvent {
        ActivityEvent::CommandStarted {
            key: key(k),
            command: command.into(),
            at_unix_ms: at,
        }
    }

    fn finish(k: &str, outcome: CommandOutcome, output: &str, at: Option<u64>) -> ActivityEvent {
        ActivityEvent::CommandFinished {
            key: key(k),
            outcome,
            output: output.into(),
            at_unix_ms: at,
        }
    }

    fn log() -> ActivityLog {
        ActivityLog::new(ActivityLimits::default())
    }

    #[test]
    fn start_then_finish_sets_state_duration_output() {
        let mut l = log();
        let id = l.apply(start("a", "cargo test", Some(1_000))).unwrap();
        assert_eq!(l.get(id).unwrap().state, EntryState::Running);
        let done = finish(
            "a",
            CommandOutcome::Failed { exit: Some(1) },
            "boom",
            Some(5_200),
        );
        assert_eq!(l.apply(done), Some(id));
        let e = l.get(id).unwrap();
        assert_eq!(e.state, EntryState::Failed { exit: Some(1) });
        assert_eq!(e.duration_ms, Some(4200));
        assert_eq!(e.output, "boom");
        assert!(!e.output_truncated);
    }

    #[test]
    fn duplicate_start_is_ignored() {
        let mut l = log();
        assert!(l.apply(start("a", "ls", None)).is_some());
        assert_eq!(l.apply(start("a", "ls", None)), None);
        assert_eq!(l.entries().count(), 1);
    }

    #[test]
    fn finish_for_unknown_key_is_dropped() {
        let mut l = log();
        assert_eq!(
            l.apply(finish("zz", CommandOutcome::Passed, "x", None)),
            None
        );
        assert_eq!(l.entries().count(), 0);
    }

    #[test]
    fn second_finish_is_ignored() {
        let mut l = log();
        l.apply(start("a", "ls", None));
        assert!(
            l.apply(finish("a", CommandOutcome::Passed, "one", None))
                .is_some()
        );
        assert_eq!(
            l.apply(finish("a", CommandOutcome::Interrupted, "two", None)),
            None
        );
        let e = l.entries().next().unwrap();
        assert_eq!(e.state, EntryState::Passed);
        assert_eq!(e.output, "one");
    }

    #[test]
    fn entry_cap_evicts_oldest() {
        let mut l = ActivityLog::new(ActivityLimits {
            max_entries: 2,
            ..Default::default()
        });
        for k in ["a", "b", "c"] {
            l.apply(start(k, k, None));
        }
        let keys: Vec<_> = l.entries().map(|e| e.key.as_str().to_owned()).collect();
        assert_eq!(keys, ["b", "c"]);
    }

    #[test]
    fn entry_output_truncated_at_limit_on_char_boundary() {
        let mut l = ActivityLog::new(ActivityLimits {
            max_entry_output: 5,
            ..Default::default()
        });
        l.apply(start("a", "x", None));
        // 'é' is 2 bytes: "aaaa" + 'é' straddles byte 5.
        l.apply(finish("a", CommandOutcome::Passed, "aaaaéé", None));
        let e = l.entries().next().unwrap();
        assert_eq!(e.output, "aaaa");
        assert!(e.output_truncated);
    }

    #[test]
    fn total_output_budget_drops_oldest_outputs_first() {
        let mut l = ActivityLog::new(ActivityLimits {
            max_entries: 10,
            max_entry_output: 10,
            max_total_output: 15,
        });
        for k in ["a", "b", "c"] {
            l.apply(start(k, k, None));
            l.apply(finish(k, CommandOutcome::Passed, "0123456789", None));
        }
        let v: Vec<_> = l.entries().collect();
        assert_eq!(v.len(), 3, "headers remain");
        assert_eq!(v[0].output, "");
        assert!(v[0].output_truncated);
        assert_eq!(v[1].output, "");
        assert_eq!(v[2].output, "0123456789");
    }

    #[test]
    fn command_capped_at_4096_chars() {
        let mut l = log();
        let long = "é".repeat(5000);
        let id = l.apply(start("a", &long, None)).unwrap();
        assert_eq!(
            l.get(id).unwrap().command.chars().count(),
            MAX_COMMAND_CHARS
        );
    }

    #[test]
    fn missing_timestamps_leave_duration_none() {
        let mut l = log();
        l.apply(start("a", "x", Some(10)));
        l.apply(start("b", "x", None));
        l.apply(finish("a", CommandOutcome::Passed, "", None));
        l.apply(finish("b", CommandOutcome::Passed, "", Some(10)));
        assert!(l.entries().all(|e| e.duration_ms.is_none()));
    }

    #[test]
    fn duplicate_start_after_finish_is_ignored() {
        let mut l = log();
        l.apply(start("a", "ls", Some(1)));
        l.apply(finish("a", CommandOutcome::Passed, "out", Some(2)));
        assert_eq!(l.apply(start("a", "ls again", Some(9))), None);
        assert_eq!(l.entries().count(), 1);
        let e = l.entries().next().unwrap();
        assert_eq!(
            (e.command.as_str(), e.state, e.output.as_str()),
            ("ls", EntryState::Passed, "out")
        );
    }

    fn run(l: &mut ActivityLog, k: &str, output: &str) {
        l.apply(start(k, k, None));
        l.apply(finish(k, CommandOutcome::Passed, output, None));
    }

    fn outputs(l: &ActivityLog) -> Vec<&str> {
        l.entries().map(|e| e.output.as_str()).collect()
    }

    #[test]
    fn total_output_accounting_survives_eviction_and_reset() {
        let limits = ActivityLimits {
            max_entries: 2,
            max_entry_output: 10,
            max_total_output: 20,
        };
        let mut l = ActivityLog::new(limits);
        run(&mut l, "a", "0123456789");
        run(&mut l, "b", "0123456789");
        // Evicts "a" (10 bytes of output): total is back to 10 before "c" arrives.
        run(&mut l, "c", "0123456789");
        assert_eq!(
            outputs(&l),
            ["0123456789", "0123456789"],
            "exactly at the budget, none dropped"
        );
        run(&mut l, "d", "01");
        // b evicted: total 10 + 2 = 12, fits; a stale total would have dropped c's output.
        assert_eq!(outputs(&l), ["0123456789", "01"]);
        run(&mut l, "e", "0123456789");
        assert_eq!(outputs(&l), ["01", "0123456789"]);

        l.reset();
        run(&mut l, "f", "0123456789");
        run(&mut l, "g", "0123456789");
        assert_eq!(
            outputs(&l),
            ["0123456789", "0123456789"],
            "reset zeroed the total"
        );
    }

    #[test]
    fn reset_clears_and_bumps_generation() {
        let mut l = log();
        l.apply(start("a", "x", None));
        assert_eq!(l.generation(), 0);
        l.reset();
        assert_eq!(l.entries().count(), 0);
        assert_eq!(l.generation(), 1);
        assert!(l.apply(start("a", "x", None)).is_some());
    }
}
