//! The Claude Code monitor: one terminal's state machine over pidfile, transcript and hooks.
//!
//! - The process in the foreground (detection by process, profile or hook, never by status app
//!   alone) has its pidfile read at once and again on every tick, while its name says it is a
//!   claude or its pidfile exists; a pidfile whose `procStart` is not the process's start is a
//!   reused pid's and ignored. The pidfile names the session; its transcript is `projects/<encoded cwd>/<id>.jsonl` when that folder lists it,
//!   else it is looked for in every `projects/*` folder, else it is watched in the encoded folder
//!   until it appears.
//! - A `SessionStart` hook names the session and its transcript. Every watched path must lie
//!   inside `<config_dir>/projects` after lexical normalisation, and session ids must be safe file
//!   stems; a monitor detected by status app alone never reads or watches anything.
//! - The watched transcript is the activity source. Bash hook events count only while no
//!   transcript is watched: the transcript has the times and the output.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use jetty_core::{
    ActivityEvent, ActivityKey, AgentInput, AgentMonitor, AgentOutput, AgentSessionId,
    CommandOutcome, Detection, ForegroundProcess, MonitorContext,
};

use super::hooks::{HookPayload, parse_hook};
use super::pidfile::{confirms, parse_pidfile};
use super::transcript::{TranscriptParser, exit_code};
use super::{encode_project_dir, is_claude_process, is_safe_session_id};
use crate::paths::lexical;

/// Most `projects/*` folders listed when looking for a transcript.
const MAX_SCAN_DIRS: usize = 1024;
/// Most bytes a pidfile read asks for: the file holds a pid, a session id and a few fields.
const PIDFILE_MAX_BYTES: usize = 16 * 1024;
/// Most bytes a folder listing read asks for (a project folder holds one transcript per session).
const LISTING_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Pidfile reads to wait before looking for an unfound transcript again (about 30 s).
const RETRY_READS: u32 = 15;

/// Claude's folders, as UTF-8 paths.
struct Paths {
    sessions: PathBuf,
    projects: PathBuf,
    projects_str: String,
}

impl Paths {
    fn new(config_dir: &Path) -> Option<Self> {
        let projects = lexical(config_dir.join("projects").to_str()?)?;
        Some(Self {
            sessions: config_dir.join("sessions"),
            projects_str: projects.to_str()?.to_owned(),
            projects,
        })
    }
}

/// Where the transcript search stands; each state waits for one listing.
enum Search {
    Idle,
    /// Listing the encoded-cwd folder.
    Encoded {
        dir: String,
    },
    /// Listing `projects/`.
    Projects,
    /// Listing the `projects/*` folders one at a time.
    Dirs {
        current: String,
        rest: VecDeque<String>,
    },
}

/// The process whose pidfile a monitor reads.
struct Followed {
    pid: u32,
    start_ticks: u64,
    /// Its pidfile.
    path: String,
    /// Whether its name says it is a claude ([`is_claude_process`]): then a missing pidfile is
    /// one not written yet, and it is read again; any other process is dropped when it has none.
    named: bool,
}

/// One terminal's Claude Code monitor.
pub(crate) struct ClaudeMonitor {
    /// `None` when the config folder is not UTF-8: no file feed, hooks only.
    paths: Option<Paths>,
    detection: Detection,
    /// The process whose pidfile is read.
    followed: Option<Followed>,
    pidfile_pending: bool,
    /// The id the pidfile gave last: it is acted on only when it changes, so a stale pidfile
    /// never undoes a newer session a hook reported.
    pidfile_session: Option<AgentSessionId>,
    session: Option<AgentSessionId>,
    cwd: Option<String>,
    search: Search,
    retry_in: u32,
    watched: Option<String>,
    parser: TranscriptParser,
    pid_name: Option<String>,
    transcript_name: Option<String>,
    title: Option<String>,
}

impl ClaudeMonitor {
    /// Starts a monitor for the Claude Code install at `config_dir`.
    pub(crate) fn start(
        config_dir: &Path,
        cx: MonitorContext,
    ) -> (Box<dyn AgentMonitor>, Vec<AgentOutput>) {
        let (m, out) = Self::new(config_dir, cx);
        (Box::new(m), out)
    }

    fn new(config_dir: &Path, cx: MonitorContext) -> (Self, Vec<AgentOutput>) {
        let mut m = Self {
            paths: Paths::new(config_dir),
            detection: cx.detection,
            followed: None,
            pidfile_pending: false,
            pidfile_session: None,
            session: None,
            cwd: cx.cwd,
            search: Search::Idle,
            retry_in: 0,
            watched: None,
            parser: TranscriptParser::new(),
            pid_name: None,
            transcript_name: None,
            title: None,
        };
        let mut out = Vec::new();
        if let Some(p) = &cx.foreground {
            m.follow(p, &mut out);
        }
        (m, out)
    }

    /// Whether this monitor may ask for pidfiles and listings: a status app alone is not enough
    /// (any program can print OSC 7501, even over ssh); a hook comes from a local process.
    fn reads_allowed(&self) -> bool {
        matches!(
            self.detection,
            Detection::ByProcess | Detection::ByProfile | Detection::ByHook
        ) && self.paths.is_some()
    }

    /// Starts reading `p`'s pidfile (the same process again changes nothing).
    fn follow(&mut self, p: &ForegroundProcess, out: &mut Vec<AgentOutput>) {
        if !self.reads_allowed() {
            self.unfollow();
            return;
        }
        if self
            .followed
            .as_ref()
            .is_some_and(|f| f.pid == p.pid && f.start_ticks == p.start_ticks)
        {
            return;
        }
        let file = self
            .paths
            .as_ref()
            .and_then(|paths| path_str(&paths.sessions.join(format!("{}.json", p.pid))));
        self.followed = file.map(|path| Followed {
            pid: p.pid,
            start_ticks: p.start_ticks,
            path,
            named: is_claude_process(p),
        });
        self.pidfile_pending = false;
        self.pidfile_session = None;
        self.request_pidfile(out);
    }

    fn unfollow(&mut self) {
        self.followed = None;
        self.pidfile_pending = false;
    }

    fn request_pidfile(&mut self, out: &mut Vec<AgentOutput>) {
        if let Some(f) = &self.followed
            && !self.pidfile_pending
        {
            self.pidfile_pending = true;
            out.push(AgentOutput::Read {
                path: f.path.clone(),
                max_bytes: PIDFILE_MAX_BYTES,
            });
        }
    }

    fn is_pending_pidfile(&self, path: &str) -> bool {
        self.pidfile_pending && self.followed.as_ref().is_some_and(|f| f.path == path)
    }

    /// The followed process has no pidfile: a claude by name has not written it yet; any other
    /// process is not a claude, and is no longer read.
    fn on_pidfile_missing(&mut self) {
        if self.followed.as_ref().is_some_and(|f| !f.named) {
            self.unfollow();
        }
    }

    fn on_pidfile(&mut self, bytes: &[u8], out: &mut Vec<AgentOutput>) {
        let Some((pid, start, named)) = self
            .followed
            .as_ref()
            .map(|f| (f.pid, f.start_ticks, f.named))
        else {
            return;
        };
        // A process its name does not reveal needs the full proof: pid and start both match.
        if !named && !confirms(bytes, pid, start) {
            self.unfollow();
            return;
        }
        let Some(pf) = parse_pidfile(bytes, pid, start) else {
            return;
        };
        let Some(id) = pf.session_id.filter(|id| is_safe_session_id(id.as_str())) else {
            return;
        };
        let changed = self.pidfile_session.as_ref() != Some(&id);
        let search = if self.session.as_ref() == Some(&id) {
            self.pidfile_session = Some(id);
            let idle = self.watched.is_none() && matches!(self.search, Search::Idle);
            if idle && self.retry_in > 0 {
                self.retry_in -= 1;
            }
            idle && self.retry_in == 0
        } else if changed {
            self.pidfile_session = Some(id.clone());
            self.switch_session(id, out);
            true
        } else {
            false
        };
        if pf.name.is_some() && pf.name != self.pid_name {
            self.pid_name = pf.name;
            self.update_title(out);
        }
        if search {
            self.cwd = pf.cwd.or(self.cwd.take());
            self.start_search(out);
        }
    }

    /// A new agent session: reset the activity if there was one before, stop the old transcript.
    fn switch_session(&mut self, id: AgentSessionId, out: &mut Vec<AgentOutput>) {
        if self.session.is_some() {
            out.push(AgentOutput::ActivityReset);
        }
        if let Some(old) = self.watched.take() {
            out.push(AgentOutput::Unwatch { path: old });
        }
        self.parser = TranscriptParser::new();
        self.transcript_name = None;
        self.search = Search::Idle;
        self.retry_in = 0;
        out.push(AgentOutput::Session(id.clone()));
        self.session = Some(id);
    }

    fn encoded_dir(&self) -> Option<String> {
        let enc = encode_project_dir(self.cwd.as_deref()?)?;
        path_str(&self.paths.as_ref()?.projects.join(enc))
    }

    fn start_search(&mut self, out: &mut Vec<AgentOutput>) {
        if !self.reads_allowed() || self.session.is_none() {
            return;
        }
        match self.encoded_dir() {
            Some(dir) => {
                out.push(AgentOutput::Read {
                    path: dir.clone(),
                    max_bytes: LISTING_MAX_BYTES,
                });
                self.search = Search::Encoded { dir };
            }
            None => self.scan_projects(out),
        }
    }

    fn scan_projects(&mut self, out: &mut Vec<AgentOutput>) {
        if let Some(paths) = &self.paths {
            out.push(AgentOutput::Read {
                path: paths.projects_str.clone(),
                max_bytes: LISTING_MAX_BYTES,
            });
            self.search = Search::Projects;
        }
    }

    /// The answer to a listing; `bytes` is `None` when the folder is missing.
    fn on_listing(&mut self, path: &str, bytes: Option<&[u8]>, out: &mut Vec<AgentOutput>) {
        let Some(file) = self.session.as_ref().map(|s| format!("{s}.jsonl")) else {
            return;
        };
        let lists = |dir: &str| {
            bytes
                .is_some_and(|b| entries(b).any(|n| n == file))
                .then(|| format!("{dir}/{file}"))
        };
        match std::mem::replace(&mut self.search, Search::Idle) {
            Search::Encoded { dir } if dir == path => match lists(&dir) {
                Some(t) => self.watch_transcript(&t, out),
                None => self.scan_projects(out),
            },
            Search::Projects if self.paths.as_ref().is_some_and(|p| p.projects_str == path) => {
                let encoded = self.cwd.as_deref().and_then(encode_project_dir);
                let rest = bytes.map_or_else(VecDeque::new, |b| {
                    entries(b)
                        .filter(|n| is_dir_name(n) && Some(*n) != encoded.as_deref())
                        .take(MAX_SCAN_DIRS)
                        .map(|n| format!("{path}/{n}"))
                        .collect()
                });
                self.next_dir(rest, out);
            }
            Search::Dirs { current, rest } if current == path => match lists(&current) {
                Some(t) => self.watch_transcript(&t, out),
                None => self.next_dir(rest, out),
            },
            other => self.search = other,
        }
    }

    fn next_dir(&mut self, mut rest: VecDeque<String>, out: &mut Vec<AgentOutput>) {
        if let Some(current) = rest.pop_front() {
            out.push(AgentOutput::Read {
                path: current.clone(),
                max_bytes: LISTING_MAX_BYTES,
            });
            self.search = Search::Dirs { current, rest };
            return;
        }
        // Found nowhere: a new session's transcript appears in the encoded folder.
        let target = self
            .encoded_dir()
            .zip(self.session.as_ref())
            .map(|(dir, id)| format!("{dir}/{id}.jsonl"));
        match target {
            Some(t) => self.watch_transcript(&t, out),
            None => self.retry_in = RETRY_READS,
        }
    }

    /// Watches `path` from its start. Every watch passes here: refused, and logged, unless reads
    /// are allowed and `path` lies inside the projects folder.
    fn watch_transcript(&mut self, path: &str, out: &mut Vec<AgentOutput>) {
        self.search = Search::Idle;
        if !self.reads_allowed() {
            return;
        }
        let Some(path) = self.paths.as_ref().and_then(|p| inside(&p.projects, path)) else {
            tracing::warn!(
                path = %path.escape_debug(),
                "ignoring a transcript path outside Claude's projects folder"
            );
            return;
        };
        if self.watched.as_deref() == Some(path.as_str()) {
            return;
        }
        if let Some(old) = self.watched.take() {
            out.push(AgentOutput::Unwatch { path: old });
        }
        self.parser = TranscriptParser::new();
        out.push(AgentOutput::Watch { path: path.clone() });
        self.watched = Some(path);
    }

    fn on_appended(&mut self, bytes: &[u8], out: &mut Vec<AgentOutput>) {
        out.extend(
            self.parser
                .feed(bytes)
                .into_iter()
                .map(AgentOutput::Activity),
        );
        if self.parser.names() != self.transcript_name.as_deref() {
            self.transcript_name = self.parser.names().map(str::to_owned);
            self.update_title(out);
        }
    }

    /// Emits the title if it changed: the pidfile's name, else the transcript's.
    fn update_title(&mut self, out: &mut Vec<AgentOutput>) {
        let title = self.pid_name.as_ref().or(self.transcript_name.as_ref());
        if let Some(t) = title
            && self.title.as_ref() != Some(t)
        {
            self.title = Some(t.clone());
            out.push(AgentOutput::Title(t.clone()));
        }
    }

    fn on_hook(&mut self, json: &[u8], out: &mut Vec<AgentOutput>) {
        let Some(h) = parse_hook(json) else {
            return;
        };
        match h.event.as_str() {
            "SessionStart" => self.on_session_start(h, out),
            "PreToolUse" | "PostToolUse" | "PostToolUseFailure" => {
                if self.watched.is_none()
                    && let Some(ev) = hook_activity(h)
                {
                    out.push(AgentOutput::Activity(ev));
                }
            }
            _ => {}
        }
    }

    fn on_session_start(&mut self, h: HookPayload, out: &mut Vec<AgentOutput>) {
        let Some(id) = h
            .session_id
            .filter(|s| is_safe_session_id(s))
            .and_then(|s| AgentSessionId::new(&s).ok())
        else {
            return;
        };
        if self.session.as_ref() != Some(&id) {
            self.switch_session(id, out);
        }
        if let Some(path) = h.transcript_path {
            self.watch_transcript(&path, out);
        }
    }
}

impl AgentMonitor for ClaudeMonitor {
    fn handle(&mut self, input: AgentInput) -> Vec<AgentOutput> {
        let mut out = Vec::new();
        match input {
            AgentInput::Foreground(Some(p)) => self.follow(&p, &mut out),
            AgentInput::Foreground(None) => self.unfollow(),
            AgentInput::Tick => self.request_pidfile(&mut out),
            AgentInput::FileRead { path, bytes } => {
                if self.is_pending_pidfile(&path) {
                    self.pidfile_pending = false;
                    self.on_pidfile(&bytes, &mut out);
                } else {
                    self.on_listing(&path, Some(&bytes), &mut out);
                }
            }
            AgentInput::FileMissing { path } => {
                if self.is_pending_pidfile(&path) {
                    self.pidfile_pending = false;
                    self.on_pidfile_missing();
                } else {
                    self.on_listing(&path, None, &mut out);
                }
            }
            AgentInput::FileAppended { path, bytes } => {
                if self.watched.as_deref() == Some(path.as_str()) {
                    self.on_appended(&bytes, &mut out);
                }
            }
            AgentInput::FileReset { path } => {
                if self.watched.as_deref() == Some(path.as_str()) {
                    self.parser = TranscriptParser::new();
                    out.push(AgentOutput::ActivityReset);
                }
            }
            AgentInput::Hook { json } => self.on_hook(&json, &mut out),
        }
        out
    }
}

/// A Bash tool hook as an activity event.
fn hook_activity(h: HookPayload) -> Option<ActivityEvent> {
    if h.tool_name.as_deref() != Some("Bash") {
        return None;
    }
    let key = ActivityKey::new(h.tool_use_id.as_deref()?).ok()?;
    Some(match h.event.as_str() {
        "PreToolUse" => ActivityEvent::CommandStarted {
            key,
            command: h.command.unwrap_or_default(),
            at_unix_ms: None,
        },
        "PostToolUse" => ActivityEvent::CommandFinished {
            key,
            outcome: CommandOutcome::Passed,
            output: String::new(),
            at_unix_ms: None,
        },
        _ => {
            let error = h.error.unwrap_or_default();
            ActivityEvent::CommandFinished {
                key,
                outcome: CommandOutcome::Failed {
                    exit: exit_code(&error),
                },
                output: error,
                at_unix_ms: None,
            }
        }
    })
}

/// The entry names in a directory listing (UTF-8 lines).
fn entries(bytes: &[u8]) -> impl Iterator<Item = &str> {
    bytes
        .split(|&b| b == b'\n')
        .filter_map(|l| std::str::from_utf8(l).ok())
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
}

/// Whether a listing entry can name a `projects/*` folder.
fn is_dir_name(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && !n.contains(['/', '\\', '\0'])
}

fn path_str(p: &Path) -> Option<String> {
    p.to_str().map(str::to_owned)
}

/// `path`, normalised, if it is an absolute `.jsonl` file strictly inside `projects`.
fn inside(projects: &Path, path: &str) -> Option<String> {
    let norm = lexical(path)?;
    let ok = norm.starts_with(projects)
        && norm != projects
        && norm.extension().is_some_and(|e| e == "jsonl");
    if ok { path_str(&norm) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_core::TerminalId;
    use jetty_core::{
        ActivityEvent, ActivityKey, AgentSessionId, CommandOutcome, Detection, ForegroundProcess,
    };

    const CFG: &str = "/home/u/.claude";
    const BASH: &[u8] = include_bytes!("../../tests/fixtures/claude/bash.jsonl");

    fn claude(pid: u32) -> ForegroundProcess {
        ForegroundProcess {
            pid,
            name: "claude".into(),
            argv: vec!["claude".into()],
            start_ticks: 9,
            ..ForegroundProcess::default()
        }
    }

    /// A claude its name does not reveal (found by its session file), or any other program.
    fn unnamed(pid: u32) -> ForegroundProcess {
        ForegroundProcess {
            name: "cc".into(),
            argv: vec!["cc".into()],
            ..claude(pid)
        }
    }

    fn start(
        detection: Detection,
        foreground: Option<ForegroundProcess>,
    ) -> (Box<dyn AgentMonitor>, Vec<AgentOutput>) {
        ClaudeMonitor::start(
            Path::new(CFG),
            MonitorContext {
                terminal: TerminalId::from(1),
                cwd: Some("/w/p".into()),
                detection,
                foreground,
            },
        )
    }

    fn read(path: &str) -> AgentOutput {
        AgentOutput::Read {
            path: path.into(),
            max_bytes: if path == PIDFILE {
                PIDFILE_MAX_BYTES
            } else {
                LISTING_MAX_BYTES
            },
        }
    }

    fn watch(path: &str) -> AgentOutput {
        AgentOutput::Watch { path: path.into() }
    }

    fn unwatch(path: &str) -> AgentOutput {
        AgentOutput::Unwatch { path: path.into() }
    }

    fn session(id: &str) -> AgentOutput {
        AgentOutput::Session(AgentSessionId::new(id).unwrap())
    }

    fn file(path: &str, bytes: &[u8]) -> AgentInput {
        AgentInput::FileRead {
            path: path.into(),
            bytes: bytes.to_vec(),
        }
    }

    fn pidfile(id: &str, name: &str) -> Vec<u8> {
        format!(r#"{{"pid":42,"sessionId":"{id}","cwd":"/w/p","name":"{name}","status":"busy"}}"#)
            .into_bytes()
    }

    fn hook(json: &str) -> AgentInput {
        AgentInput::Hook {
            json: json.as_bytes().to_vec(),
        }
    }

    fn is_io(o: &AgentOutput) -> bool {
        matches!(
            o,
            AgentOutput::Read { .. } | AgentOutput::Watch { .. } | AgentOutput::Unwatch { .. }
        )
    }

    const PIDFILE: &str = "/home/u/.claude/sessions/42.json";
    const DIR: &str = "/home/u/.claude/projects/-w-p";
    const T1: &str = "/home/u/.claude/projects/-w-p/s-1.jsonl";
    const T2: &str = "/home/u/.claude/projects/-w-p/s-2.jsonl";

    /// A `ByProcess` monitor watching `T1`.
    fn watching_t1() -> Box<dyn AgentMonitor> {
        let (mut m, first) = start(Detection::ByProcess, Some(claude(42)));
        assert_eq!(first, vec![read(PIDFILE)]);
        assert_eq!(
            m.handle(file(PIDFILE, &pidfile("s-1", "fixing"))),
            vec![
                session("s-1"),
                AgentOutput::Title("fixing".into()),
                read(DIR)
            ]
        );
        assert_eq!(
            m.handle(file(DIR, b"other.jsonl\ns-1.jsonl\n")),
            vec![watch(T1)]
        );
        m
    }

    #[test]
    fn process_start_reads_pidfile_and_watches_transcript() {
        let mut m = watching_t1();
        let outs = m.handle(AgentInput::FileAppended {
            path: T1.into(),
            bytes: BASH.to_vec(),
        });
        assert_eq!(outs.len(), 8, "{outs:#?}");
        assert!(outs.iter().all(|o| matches!(o, AgentOutput::Activity(_))));
        // Appends to another file are ignored.
        let other = AgentInput::FileAppended {
            path: T2.into(),
            bytes: BASH.to_vec(),
        };
        assert_eq!(m.handle(other), Vec::new());
        assert_eq!(
            m.handle(AgentInput::FileReset { path: T1.into() }),
            vec![AgentOutput::ActivityReset]
        );
        // The transcript's custom title does not override the pidfile's name.
        let named = AgentInput::FileAppended {
            path: T1.into(),
            bytes: b"{\"type\":\"custom-title\",\"customTitle\":\"other\"}\n".to_vec(),
        };
        assert_eq!(m.handle(named), Vec::new());
    }

    #[test]
    fn transcript_found_by_listing_fallback() {
        let (mut m, _) = start(Detection::ByProcess, Some(claude(42)));
        m.handle(file(PIDFILE, &pidfile("s-1", "")));
        let projects = "/home/u/.claude/projects";
        assert_eq!(
            m.handle(AgentInput::FileMissing { path: DIR.into() }),
            vec![read(projects)]
        );
        assert_eq!(
            m.handle(file(projects, b"a\n-w-p\n..\nb\n")),
            vec![read("/home/u/.claude/projects/a")]
        );
        assert_eq!(
            m.handle(file("/home/u/.claude/projects/a", b"x.jsonl\n")),
            vec![read("/home/u/.claude/projects/b")]
        );
        assert_eq!(
            m.handle(file("/home/u/.claude/projects/b", b"s-1.jsonl\n")),
            vec![watch("/home/u/.claude/projects/b/s-1.jsonl")]
        );

        // Found nowhere: the new session's file will appear in the encoded folder.
        let (mut m, _) = start(Detection::ByProcess, Some(claude(42)));
        m.handle(file(PIDFILE, &pidfile("s-1", "")));
        m.handle(file(DIR, b""));
        assert_eq!(m.handle(file(projects, b"-w-p\n")), vec![watch(T1)]);
    }

    #[test]
    fn session_switch_resets_activity() {
        let mut m = watching_t1();
        assert_eq!(m.handle(AgentInput::Tick), vec![read(PIDFILE)]);
        assert_eq!(m.handle(AgentInput::Tick), Vec::new(), "one read in flight");
        // The same session: nothing new.
        assert_eq!(
            m.handle(file(PIDFILE, &pidfile("s-1", "fixing"))),
            Vec::new()
        );

        assert_eq!(m.handle(AgentInput::Tick), vec![read(PIDFILE)]);
        let mut outs = m.handle(file(PIDFILE, &pidfile("s-2", "fixing")));
        outs.extend(m.handle(file(DIR, b"s-1.jsonl\ns-2.jsonl\n")));
        let pos = |o: &AgentOutput| outs.iter().position(|x| x == o).unwrap();
        assert!(
            pos(&AgentOutput::ActivityReset) < pos(&unwatch(T1)),
            "{outs:?}"
        );
        assert!(pos(&unwatch(T1)) < pos(&watch(T2)), "{outs:?}");
        assert!(outs.contains(&session("s-2")));
        // The old transcript's appends no longer count.
        let late = AgentInput::FileAppended {
            path: T1.into(),
            bytes: BASH.to_vec(),
        };
        assert_eq!(m.handle(late), Vec::new());
    }

    #[test]
    fn spoofed_status_app_emits_no_reads() {
        let (mut m, first) = start(Detection::ByStatusApp, Some(claude(42)));
        assert!(!first.iter().any(is_io), "{first:?}");
        for input in [
            AgentInput::Tick,
            AgentInput::Foreground(Some(claude(43))),
            file(PIDFILE, &pidfile("s-1", "x")),
            file(DIR, b"s-1.jsonl\n"),
            AgentInput::Tick,
            hook(&format!(
                r#"{{"hook_event_name":"SessionStart","session_id":"s-1","transcript_path":"{T1}"}}"#
            )),
        ] {
            let outs = m.handle(input);
            assert!(!outs.iter().any(is_io), "{outs:?}");
        }
    }

    #[test]
    fn hook_transcript_outside_config_dir_is_ignored() {
        for path in [
            "/etc/passwd",
            "/home/u/.claude/projects/../../x",
            "/home/u/.claude/projects/../sessions/1.jsonl",
            "/home/u/.claude/projectsX/a.jsonl",
            "/home/u/.claude/projects-evil/a.jsonl",
            "/home/u/.claude/projects",
            "//etc/x.jsonl",
            "home/u/.claude/projects/-w/s.jsonl",
        ] {
            let (mut m, _) = start(Detection::ByProfile, None);
            let outs = m.handle(hook(&format!(
                r#"{{"hook_event_name":"SessionStart","session_id":"s-1","source":"startup","transcript_path":"{path}"}}"#
            )));
            assert_eq!(outs, vec![session("s-1")], "{path}");
        }
        let (mut m, _) = start(Detection::ByProfile, None);
        let outs = m.handle(hook(
            r#"{"hook_event_name":"SessionStart","session_id":"s-1","transcript_path":"/home/u/.claude/projects/-w/./x/../s-1.jsonl"}"#,
        ));
        assert_eq!(
            outs,
            vec![
                session("s-1"),
                watch("/home/u/.claude/projects/-w/s-1.jsonl")
            ]
        );
        let (mut m, _) = start(Detection::ByProfile, None);
        let outs = m.handle(hook(
            r#"{"hook_event_name":"SessionStart","session_id":"s-1","transcript_path":"/home/u/.claude//projects//-w/s-1.jsonl"}"#,
        ));
        assert_eq!(
            outs,
            vec![
                session("s-1"),
                watch("/home/u/.claude/projects/-w/s-1.jsonl")
            ]
        );
    }

    #[test]
    fn traversal_session_id_is_refused() {
        let evil = "../../../../etc/x";
        // From the pidfile: no session, no listing, and no watch once a search would end.
        let (mut m, _) = start(Detection::ByProcess, Some(claude(42)));
        let mut outs = m.handle(file(PIDFILE, &pidfile(evil, "")));
        outs.extend(m.handle(AgentInput::FileMissing { path: DIR.into() }));
        outs.extend(m.handle(file("/home/u/.claude/projects", b"")));
        assert_eq!(outs, Vec::new());
        for id in ["-rf", "a/b", "a.b", ".."] {
            let (mut m, _) = start(Detection::ByProcess, Some(claude(42)));
            assert_eq!(
                m.handle(file(PIDFILE, &pidfile(id, ""))),
                Vec::new(),
                "{id}"
            );
        }
        // From a hook, even with a transcript path inside the projects folder.
        let (mut m, _) = start(Detection::ByProfile, None);
        let outs = m.handle(hook(&format!(
            r#"{{"hook_event_name":"SessionStart","session_id":"{evil}","transcript_path":"{T1}"}}"#
        )));
        assert_eq!(outs, Vec::new());
    }

    #[test]
    fn every_watch_is_contained() {
        let cx = MonitorContext {
            terminal: TerminalId::from(1),
            cwd: None,
            detection: Detection::ByProcess,
            foreground: None,
        };
        let (mut m, _) = ClaudeMonitor::new(Path::new(CFG), cx);
        let mut out = Vec::new();
        m.watch_transcript(&format!("{DIR}/../../../../etc/x.jsonl"), &mut out);
        m.watch_transcript("/etc/x.jsonl", &mut out);
        assert_eq!(out, Vec::new());
        assert_eq!(m.watched, None);
        m.watch_transcript(T1, &mut out);
        assert_eq!(out, vec![watch(T1)]);
    }

    #[test]
    fn hook_switch_then_unchanged_pidfile_emits_nothing() {
        let mut m = watching_t1();
        // `/clear`: the hook names s-2 before the pidfile catches up.
        let outs = m.handle(hook(&format!(
            r#"{{"hook_event_name":"SessionStart","session_id":"s-2","source":"clear","transcript_path":"{T2}"}}"#
        )));
        assert_eq!(
            outs,
            vec![
                AgentOutput::ActivityReset,
                unwatch(T1),
                session("s-2"),
                watch(T2)
            ]
        );
        assert_eq!(m.handle(AgentInput::Tick), vec![read(PIDFILE)]);
        assert_eq!(
            m.handle(file(PIDFILE, &pidfile("s-1", "fixing"))),
            Vec::new()
        );
        // When the pidfile catches up, nothing changes either.
        m.handle(AgentInput::Tick);
        assert_eq!(
            m.handle(file(PIDFILE, &pidfile("s-2", "fixing"))),
            Vec::new()
        );
    }

    #[test]
    fn hooks_report_session_and_bash_activity() {
        let (mut m, first) = start(Detection::ByProfile, None);
        assert_eq!(first, Vec::new());
        assert_eq!(
            m.handle(hook(
                r#"{"hook_event_name":"SessionStart","session_id":"s-1","source":"startup"}"#
            )),
            vec![session("s-1")]
        );
        let key = ActivityKey::new("toolu_1").unwrap();
        assert_eq!(
            m.handle(hook(
                r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_use_id":"toolu_1","tool_input":{"command":"make"}}"#
            )),
            vec![AgentOutput::Activity(ActivityEvent::CommandStarted {
                key: key.clone(),
                command: "make".into(),
                at_unix_ms: None,
            })]
        );
        assert_eq!(
            m.handle(hook(
                r#"{"hook_event_name":"PostToolUseFailure","tool_name":"Bash","tool_use_id":"toolu_1","error":"Exit code 3"}"#
            )),
            vec![AgentOutput::Activity(ActivityEvent::CommandFinished {
                key,
                outcome: CommandOutcome::Failed { exit: Some(3) },
                output: "Exit code 3".into(),
                at_unix_ms: None,
            })]
        );
        assert!(matches!(
            m.handle(hook(
                r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","tool_use_id":"toolu_2"}"#
            ))[..],
            [AgentOutput::Activity(ActivityEvent::CommandFinished {
                outcome: CommandOutcome::Passed,
                ..
            })]
        ));
        assert_eq!(
            m.handle(hook(
                r#"{"hook_event_name":"PreToolUse","tool_name":"Read","tool_use_id":"toolu_3"}"#
            )),
            Vec::new()
        );
        // A new id after /clear resets the activity first.
        assert_eq!(
            m.handle(hook(
                r#"{"hook_event_name":"SessionStart","session_id":"s-2","source":"clear"}"#
            )),
            vec![AgentOutput::ActivityReset, session("s-2")]
        );
        // Once the transcript is watched it is the only activity source (it has times and output).
        assert_eq!(
            m.handle(hook(&format!(
                r#"{{"hook_event_name":"SessionStart","session_id":"s-2","source":"compact","transcript_path":"{T2}"}}"#
            ))),
            vec![watch(T2)]
        );
        assert_eq!(
            m.handle(hook(r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_use_id":"toolu_4","tool_input":{"command":"ls"}}"#)),
            Vec::new()
        );
    }

    #[test]
    fn foreground_claude_starts_pidfile_reads() {
        let (mut m, first) = start(Detection::ByProfile, None);
        assert_eq!(first, Vec::new());
        assert_eq!(m.handle(AgentInput::Tick), Vec::new());
        assert_eq!(
            m.handle(AgentInput::Foreground(Some(claude(42)))),
            vec![read(PIDFILE)]
        );
        m.handle(AgentInput::FileMissing {
            path: PIDFILE.into(),
        });
        // claude left the foreground: no more pidfile reads.
        m.handle(AgentInput::Foreground(None));
        assert_eq!(m.handle(AgentInput::Tick), Vec::new());
    }

    /// A process its name does not reveal is followed through its session file: kept while the
    /// file exists, dropped (no more reads) once it is missing.
    #[test]
    fn an_unnamed_process_is_followed_while_its_session_file_exists() {
        let (mut m, first) = start(Detection::ByProcess, Some(unnamed(42)));
        assert_eq!(first, vec![read(PIDFILE)]);
        let named = r#"{"pid":42,"procStart":"9","sessionId":"s-1","cwd":"/w/p"}"#;
        assert_eq!(
            m.handle(file(PIDFILE, named.as_bytes())),
            vec![session("s-1"), read(DIR)]
        );
        assert_eq!(m.handle(AgentInput::Tick), vec![read(PIDFILE)]);

        // A shell (or any program) without one: one read, then none.
        let (mut m, _) = start(Detection::ByProfile, None);
        assert_eq!(
            m.handle(AgentInput::Foreground(Some(unnamed(42)))),
            vec![read(PIDFILE)]
        );
        m.handle(AgentInput::FileMissing {
            path: PIDFILE.into(),
        });
        assert_eq!(m.handle(AgentInput::Tick), Vec::new());
        // A named claude keeps being read until its file appears.
        let (mut m, _) = start(Detection::ByProcess, Some(claude(42)));
        m.handle(AgentInput::FileMissing {
            path: PIDFILE.into(),
        });
        assert_eq!(m.handle(AgentInput::Tick), vec![read(PIDFILE)]);
    }

    /// A file left by an earlier process with the same pid names nothing.
    #[test]
    fn a_session_file_from_a_reused_pid_is_ignored() {
        let (mut m, _) = start(Detection::ByProcess, Some(claude(42)));
        let stale = r#"{"pid":42,"procStart":"8","sessionId":"s-1","cwd":"/w/p"}"#;
        assert_eq!(m.handle(file(PIDFILE, stale.as_bytes())), Vec::new());
    }

    /// Hooks reach Jetty only from a local process of the user: a monitor started by one reads
    /// files as one started by process does.
    #[test]
    fn a_hook_detected_monitor_may_read() {
        let (mut m, first) = start(Detection::ByHook, None);
        assert_eq!(first, Vec::new());
        assert_eq!(
            m.handle(hook(&format!(
                r#"{{"hook_event_name":"SessionStart","session_id":"s-1","transcript_path":"{T1}"}}"#
            ))),
            vec![session("s-1"), watch(T1)]
        );
    }
}
