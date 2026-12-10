//! Which process of a terminal's foreground is its agent.
//!
//! The server reports the foreground process group's leader. An agent is often not the leader:
//! `npx` and `bunx` lead with the package runner, a wrapper script or `node` launcher may start
//! the agent as a child. So for a program (not the shell) in the foreground, every process of the
//! group is sampled (name, command line, executable, the environment variables adapters name)
//! together with each adapter's identity file, and the first process an adapter recognises by
//! process becomes the terminal's foreground; with none, the leader stays.
//!
//! An agent can be recognisable only a moment after it starts (it writes its identity file at
//! start-up, a launcher `exec`s it later), so an unrecognised program is sampled again on polls
//! 1, 2, 4, 8 and 16 after the change (about 4 s), and after that its leader's identity is looked
//! up on every tick: a change (an `exec`) samples the group again.

use jetty_core::{AgentInput, DetectContext, Detection, ForegroundProcess, TerminalId};

use super::HostThread;
use super::terminal::Terminal;
use crate::files::{confine, read_at};
use crate::guard::guarded;

/// Most bytes of an identity file read: Claude Code's session file is under 1 KiB.
const MAX_IDENTITY_FILE: usize = 64 * 1024;

/// The last poll (counted from the change) on which an unrecognised program is sampled again.
const LAST_RECHECK_POLL: u8 = 16;

impl HostThread {
    /// Process `pid` with the environment variables the adapters name.
    fn sample(&self, pid: u32) -> Option<ForegroundProcess> {
        let mut p = self.processes.foreground(pid)?;
        p.env = self
            .adapters
            .iter()
            .flat_map(|a| guarded("process_env", || a.adapter.process_env()).unwrap_or_default())
            .filter_map(|name| {
                let value = self.processes.env_var(pid, name)?;
                Some(((*name).to_owned(), value))
            })
            .collect();
        Some(p)
    }

    /// The identity files the adapters name for `p`, as read; unreadable ones, and ones outside
    /// their adapter's file roots (ADR-0019), are left out.
    fn identity_files(&self, p: &ForegroundProcess) -> Vec<(String, Vec<u8>)> {
        self.adapters
            .iter()
            .filter_map(|a| {
                let path = guarded("identity_file", || a.adapter.identity_file(p)).flatten()?;
                let open = confine(&a.roots, &path)?;
                match read_at(&open, &path, MAX_IDENTITY_FILE) {
                    AgentInput::FileRead { bytes, .. } => Some((path, bytes)),
                    _ => None,
                }
            })
            .collect()
    }

    /// Whether some adapter recognises `p` by process, given its identity files.
    fn recognised(&self, p: &ForegroundProcess, files: &[(String, Vec<u8>)]) -> bool {
        let cx = DetectContext {
            foreground: Some(p.clone()),
            identity_files: files.to_vec(),
            ..DetectContext::default()
        };
        self.adapters
            .iter()
            .any(|a| guarded("detect", || a.adapter.detect(&cx)) == Some(Detection::ByProcess))
    }

    /// Samples `terminal`'s foreground again and picks its agent process (see the module doc);
    /// returns whether the chosen process changed.
    pub(super) fn resolve_foreground(&mut self, terminal: TerminalId) -> bool {
        let Some(t) = self.terminals.get(&terminal) else {
            return false;
        };
        let (pgid, shell) = (t.foreground_pid, t.foreground_shell);
        let leader = pgid.and_then(|p| self.sample(p));
        let mut chosen = leader.clone();
        let mut files = leader
            .as_ref()
            .map_or_else(Vec::new, |p| self.identity_files(p));
        let mut matched = leader.as_ref().is_some_and(|p| self.recognised(p, &files));
        if let (Some(pgid), false, false) = (pgid, shell, matched) {
            for pid in self.processes.group(pgid) {
                if pid == pgid {
                    continue;
                }
                let Some(p) = self.sample(pid) else {
                    continue;
                };
                let f = self.identity_files(&p);
                if self.recognised(&p, &f) {
                    (chosen, files, matched) = (Some(p), f, true);
                    break;
                }
            }
        }
        let Some(t) = self.terminals.get_mut(&terminal) else {
            return false;
        };
        let changed = t.foreground != chosen;
        t.leader = leader;
        t.foreground = chosen;
        t.identity_files = files;
        t.matched = matched;
        changed
    }

    /// Every poll: samples again the terminals whose program is in its recheck window (polls 1,
    /// 2, 4, 8 and 16 after the change) and not recognised yet.
    pub(super) fn recheck_foregrounds(&mut self) {
        let due: Vec<TerminalId> = self
            .terminals
            .iter_mut()
            .filter(|(_, t)| t.unrecognised_program())
            .filter_map(|(id, t)| {
                let poll = t.recheck_poll?;
                let next = poll.checked_add(1).filter(|n| *n <= LAST_RECHECK_POLL);
                t.recheck_poll = next;
                next.filter(|n| n.is_power_of_two()).map(|_| *id)
            })
            .collect();
        for terminal in due {
            if self.resolve_foreground(terminal) {
                self.detect(terminal, true);
            }
        }
    }

    /// Every tick: looks up again the leader of each terminal whose program is unrecognised and
    /// past its recheck window; a changed one (an `exec`) samples the group again and opens a
    /// new window.
    pub(super) fn watch_execs(&mut self) {
        let waiting: Vec<(TerminalId, u32)> = self
            .terminals
            .iter()
            .filter(|(_, t)| t.unrecognised_program() && t.recheck_poll.is_none())
            .filter_map(|(id, t)| Some((*id, t.foreground_pid?)))
            .collect();
        for (terminal, pid) in waiting {
            let now = self.processes.foreground(pid);
            let exec = self
                .terminals
                .get(&terminal)
                .is_some_and(|t| !same_program(t.leader.as_ref(), now.as_ref()));
            if !exec {
                continue;
            }
            if let Some(t) = self.terminals.get_mut(&terminal) {
                t.recheck_poll = Some(0);
            }
            if self.resolve_foreground(terminal) {
                self.detect(terminal, true);
            }
        }
    }
}

/// Whether `a` and `b` are the same program in the same process (the identity looked up again,
/// without the sampled environment).
fn same_program(a: Option<&ForegroundProcess>, b: Option<&ForegroundProcess>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            a.pid == b.pid
                && a.start_ticks == b.start_ticks
                && a.name == b.name
                && a.argv == b.argv
                && a.exe == b.exe
        }
        (None, None) => true,
        _ => false,
    }
}

impl Terminal {
    /// Whether a program (not the shell) has the foreground and no adapter recognises any of
    /// its group by process.
    pub(super) fn unrecognised_program(&self) -> bool {
        self.foreground_pid.is_some() && !self.foreground_shell && !self.matched
    }
}
