//! The window's link worker: a thread that does what links need from the file system and the desktop,
//! so none of it runs on the UI thread. It checks and sniffs files (through a [`FileReader`], cached by
//! path for [`FACTS_TTL`]) and names the desktop's apps (through a [`Desktop`]: the default
//! `text/plain` app once, a media type's default app once per type).
//!
//! The window sends [`Job`]s and drains [`Reply`]s each frame; the thread wakes the window after each
//! reply. Every `Desktop` call the window makes goes through here: opening a link or the user guides
//! is a [`Job::Open`], and its outcome comes back as a [`Reply::Opened`]. Before a file goes to the
//! desktop the worker checks it again ([`Open`]), so a file deleted or changed since its hover fails
//! with an error instead of reaching the opener.
//!
//! Tests build the worker [`inline`](LinkWorker::inline): a job runs when it is sent and its reply
//! waits in the channel, so a test drains it deterministically.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use jetty_platform::{Desktop, DesktopApp};
use jetty_preview::{FileFacts, FileKind, FileReader};
use jetty_protocol::TerminalId;

/// How long a file's facts are reused: a file written after a check becomes a link this soon.
pub(super) const FACTS_TTL: Duration = Duration::from_secs(2);

/// Past this many cached files, expired entries are pruned on the next insert.
const FACTS_PRUNE_AT: usize = 64;

/// The most files cached, fresh or not.
const FACTS_CAP: usize = 256;

/// What a [`Job::Open`] opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Open {
    /// An address, in the browser. Only `http://` and `https://` reach the desktop.
    Url(String),
    /// A file or folder the link's check found to be `kind`, with the desktop's opener. The worker
    /// checks it again first: it must still be there and still be `kind`, and never `Other`.
    Path {
        /// The file or folder.
        path: String,
        /// What the hover's check found.
        kind: FileKind,
    },
    /// A GUI editor's `argv`, started detached, opening the text file `file` (checked again as for
    /// [`Open::Path`]).
    Editor {
        /// Program and arguments, `file` one of them.
        argv: Vec<String>,
        /// The text file.
        file: String,
    },
}

impl Open {
    /// What a failure's notice names: the address or the file.
    pub(super) fn target(&self) -> &str {
        match self {
            Self::Url(url) => url,
            Self::Path { path, .. } => path,
            Self::Editor { file, .. } => file,
        }
    }
}

/// Who asked to open, which says how a failure is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Origin {
    /// A Ctrl+click on a link.
    Link,
    /// Help › User Guides.
    UserGuides,
}

/// Work for the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Job {
    /// Check and sniff `path`, the file the server answered to request `request` in `term`, and name
    /// the app for its type.
    Facts {
        /// The terminal the link is in.
        term: TerminalId,
        /// The `LinkAt` request the link answered.
        request: u32,
        /// The file.
        path: String,
    },
    /// Open `open` on the desktop, for `origin`.
    Open {
        /// What to open.
        open: Open,
        /// Who asked.
        origin: Origin,
    },
}

impl Job {
    /// Whether a newer `self` makes `older` pointless: only the newest file check matters, as the
    /// window wants the file under the pointer now.
    fn supersedes(&self, older: &Self) -> bool {
        matches!((self, older), (Self::Facts { .. }, Self::Facts { .. }))
    }
}

/// What the worker answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Reply {
    /// The answer to [`Job::Facts`].
    Facts {
        /// The job's terminal.
        term: TerminalId,
        /// The job's request.
        request: u32,
        /// `None`: missing, unreadable, or neither a regular file nor a folder.
        facts: Option<FileFacts>,
        /// The desktop's app for it: the default `text/plain` app for text, the type's default
        /// app for an image, audio or video; `None` otherwise or when unknown.
        app: Option<DesktopApp>,
    },
    /// The outcome of [`Job::Open`].
    Opened {
        /// The job's target.
        open: Open,
        /// The job's origin.
        origin: Origin,
        /// The error's text when it failed.
        result: Result<(), String>,
    },
}

impl Reply {
    /// The failed outcome of `job` when no worker runs it; `None` for a job that needs no answer.
    fn not_run(job: Job) -> Option<Self> {
        match job {
            Job::Facts { .. } => None,
            Job::Open { open, origin } => Some(Self::Opened {
                open,
                origin,
                result: Err("Jetty's link worker is not running".to_owned()),
            }),
        }
    }
}

/// Whether `url` is an `http://` or `https://` address (schemes are case-insensitive).
fn is_web_url(url: &str) -> bool {
    ["https://", "http://"].iter().any(|prefix| {
        url.get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
            && url.len() > prefix.len()
    })
}

/// Drops every job a later one in `jobs` supersedes, keeping the order of the rest.
fn prune_superseded(jobs: &mut Vec<Job>) {
    let mut kept: Vec<Job> = Vec::with_capacity(jobs.len());
    for job in jobs.drain(..) {
        kept.retain(|older| !job.supersedes(older));
        kept.push(job);
    }
    *jobs = kept;
}

/// The worker's state and its jobs' work, without the thread.
struct WorkerCore {
    files: Arc<dyn FileReader>,
    desktop: Arc<dyn Desktop>,
    /// Each file's facts and when they were read.
    facts: HashMap<String, (Instant, Option<FileFacts>)>,
    /// Each type's default app, once asked (`text/plain` for every text file).
    apps: HashMap<String, Option<DesktopApp>>,
}

impl WorkerCore {
    fn new(files: Arc<dyn FileReader>, desktop: Arc<dyn Desktop>) -> Self {
        Self {
            files,
            desktop,
            facts: HashMap::new(),
            apps: HashMap::new(),
        }
    }

    /// Does `job` at `now`.
    fn run(&mut self, job: Job, now: Instant) -> Reply {
        match job {
            Job::Facts {
                term,
                request,
                path,
            } => {
                let facts = self.facts_of(path, now);
                let app = facts.as_ref().and_then(|f| self.app_for(f));
                Reply::Facts {
                    term,
                    request,
                    facts,
                    app,
                }
            }
            Job::Open { open, origin } => {
                let result = self.open(&open, now).map_err(|e| e.to_string());
                Reply::Opened {
                    open,
                    origin,
                    result,
                }
            }
        }
    }

    /// Opens `open` on the desktop, a file only once checked again at `now`.
    fn open(&mut self, open: &Open, now: Instant) -> io::Result<()> {
        match open {
            Open::Url(url) if is_web_url(url) => self.desktop.open_url(url),
            Open::Url(_) => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Jetty opens http and https addresses only",
            )),
            Open::Path { path, kind } => {
                self.check_again(path, *kind, now)?;
                self.desktop.open_path(Path::new(path))
            }
            Open::Editor { argv, file } => {
                self.check_again(file, FileKind::Text, now)?;
                self.desktop.spawn_detached(argv)
            }
        }
    }

    /// Reads `path`'s facts afresh (not from the cache) and requires it to still be there and still
    /// be `kind`, which is never `Other`.
    fn check_again(&mut self, path: &str, kind: FileKind, now: Instant) -> io::Result<()> {
        if kind == FileKind::Other {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Jetty opens text and media files and folders only",
            ));
        }
        self.facts.remove(path);
        match self.facts_of(path.to_owned(), now) {
            Some(f) if f.kind == kind => Ok(()),
            Some(_) => Err(io::Error::other("it changed since Jetty checked it")),
            None => Err(io::Error::new(
                io::ErrorKind::NotFound,
                "it is no longer there",
            )),
        }
    }

    /// `path`'s facts, from the cache while they are younger than [`FACTS_TTL`].
    fn facts_of(&mut self, path: String, now: Instant) -> Option<FileFacts> {
        if let Some((at, facts)) = self.facts.get(&path)
            && now.saturating_duration_since(*at) < FACTS_TTL
        {
            return facts.clone();
        }
        let facts = self.files.facts(Path::new(&path)).unwrap_or_else(|e| {
            tracing::debug!(error = %e, "a linked file could not be checked");
            None
        });
        if self.facts.len() >= FACTS_PRUNE_AT {
            self.facts
                .retain(|_, (at, _)| now.saturating_duration_since(*at) < FACTS_TTL);
        }
        if self.facts.len() >= FACTS_CAP {
            // All fresh (a pointer sweeping many files within 2 s): the oldest makes room.
            let oldest = self
                .facts
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(path, _)| path.clone());
            if let Some(oldest) = oldest {
                self.facts.remove(&oldest);
            }
        }
        self.facts.insert(path, (now, facts.clone()));
        facts
    }

    /// The desktop's app for a file with `facts`.
    fn app_for(&mut self, facts: &FileFacts) -> Option<DesktopApp> {
        let mime = match facts.kind {
            // The editor table keys on the default text app, whatever the file's own type.
            FileKind::Text => "text/plain",
            FileKind::Image | FileKind::Audio | FileKind::Video => facts.mime.as_deref()?,
            FileKind::Folder | FileKind::Other => return None,
        };
        if let Some(app) = self.apps.get(mime) {
            return app.clone();
        }
        let app = self.desktop.default_app(mime);
        self.apps.insert(mime.to_owned(), app.clone());
        app
    }
}

/// How jobs reach the work.
enum Mode {
    /// A thread runs them.
    Thread(Sender<Job>),
    /// Tests: run when sent.
    #[cfg(test)]
    Inline(Box<WorkerCore>, Sender<Reply>),
    /// The thread could not start: jobs are dropped (file links never hover).
    Off,
}

/// The window's handle on the worker; see the module docs.
pub(super) struct LinkWorker {
    mode: Mode,
    replies: Receiver<Reply>,
    /// Answers a job no worker runs (an open's failure), so the window still hears of it.
    not_run: Sender<Reply>,
}

impl LinkWorker {
    /// Starts the worker thread; `wake` runs after each reply (a repaint request). If the thread
    /// cannot start, the worker is off (logged) and file links never hover.
    pub(super) fn spawn(
        files: Arc<dyn FileReader>,
        desktop: Arc<dyn Desktop>,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (jobs_tx, jobs_rx) = unbounded::<Job>();
        let (replies_tx, replies) = unbounded();
        let not_run = replies_tx.clone();
        let mut core = WorkerCore::new(files, desktop);
        let spawned = std::thread::Builder::new()
            .name("jetty-links".into())
            .spawn(move || {
                let mut batch = Vec::new();
                // Ends when the window drops its sender.
                while let Ok(first) = jobs_rx.recv() {
                    batch.push(first);
                    batch.extend(jobs_rx.try_iter());
                    prune_superseded(&mut batch);
                    for job in batch.drain(..) {
                        if replies_tx.send(core.run(job, Instant::now())).is_err() {
                            return;
                        }
                        wake();
                    }
                }
            });
        let mode = match spawned {
            Ok(_) => Mode::Thread(jobs_tx),
            Err(e) => {
                tracing::warn!(error = %e, "the link worker did not start; file links will not show");
                Mode::Off
            }
        };
        Self {
            mode,
            replies,
            not_run,
        }
    }

    /// A worker that runs each job when it is sent, on the caller's thread (tests only).
    #[cfg(test)]
    pub(super) fn inline(files: Arc<dyn FileReader>, desktop: Arc<dyn Desktop>) -> Self {
        let (tx, replies) = unbounded();
        Self {
            mode: Mode::Inline(Box::new(WorkerCore::new(files, desktop)), tx.clone()),
            replies,
            not_run: tx,
        }
    }

    /// Hands `job` to the worker; its reply comes from [`try_recv`](Self::try_recv). With no worker
    /// running, an open fails at once (its reply says so) and a file check is dropped.
    pub(super) fn send(&mut self, job: Job) {
        let unsent = match &mut self.mode {
            Mode::Thread(tx) => match tx.send(job) {
                Ok(()) => None,
                Err(e) => {
                    tracing::warn!("the link worker stopped; file links will not show");
                    self.mode = Mode::Off;
                    Some(e.into_inner())
                }
            },
            #[cfg(test)]
            Mode::Inline(core, tx) => {
                let _ = tx.send(core.run(job, Instant::now()));
                None
            }
            Mode::Off => Some(job),
        };
        if let Some(reply) = unsent.and_then(Reply::not_run) {
            let _ = self.not_run.send(reply);
        }
    }

    /// The next reply that arrived, if any.
    pub(super) fn try_recv(&self) -> Option<Reply> {
        self.replies.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{DesktopCall, FakeDesktop, FakeFiles};
    use super::*;

    fn text() -> FileFacts {
        FileFacts {
            kind: FileKind::Text,
            mime: Some("text/plain".into()),
        }
    }

    fn png() -> FileFacts {
        FileFacts {
            kind: FileKind::Image,
            mime: Some("image/png".into()),
        }
    }

    fn facts_job(path: &str) -> Job {
        Job::Facts {
            term: TerminalId::from(1),
            request: 7,
            path: path.into(),
        }
    }

    fn app(id: &str, name: &str) -> DesktopApp {
        DesktopApp {
            id: id.into(),
            name: name.into(),
        }
    }

    #[test]
    fn facts_are_cached_for_two_seconds() {
        let files = FakeFiles::with(&[("/a.txt", Some(text()))]);
        let mut core = WorkerCore::new(files.clone(), Arc::new(FakeDesktop::default()));
        let t0 = Instant::now();
        for t in [t0, t0 + Duration::from_millis(1999)] {
            let Reply::Facts { facts, .. } = core.run(facts_job("/a.txt"), t) else {
                panic!("a facts reply");
            };
            assert_eq!(facts, Some(text()));
        }
        assert_eq!(files.calls(), 1, "read once within the 2 s");
        core.run(facts_job("/a.txt"), t0 + FACTS_TTL);
        assert_eq!(files.calls(), 2, "read again once expired");
    }

    #[test]
    fn the_facts_cache_is_capped() {
        let paths: Vec<String> = (0..=FACTS_CAP).map(|n| format!("/f{n}")).collect();
        let entries: Vec<(&str, Option<FileFacts>)> =
            paths.iter().map(|p| (p.as_str(), Some(text()))).collect();
        let files = FakeFiles::with(&entries);
        let mut core = WorkerCore::new(files.clone(), Arc::new(FakeDesktop::default()));
        let t0 = Instant::now();
        // Every entry is fresh (well inside the 2 s), each a little newer than the last.
        for (n, path) in paths.iter().enumerate() {
            let at = t0 + Duration::from_micros(u64::try_from(n).expect("small"));
            core.run(facts_job(path), at);
        }
        assert_eq!(core.facts.len(), FACTS_CAP, "held to the cap");
        assert_eq!(files.calls(), FACTS_CAP + 1);
        let later = t0 + Duration::from_millis(10);
        core.run(facts_job(&paths[FACTS_CAP]), later);
        assert_eq!(files.calls(), FACTS_CAP + 1, "the newest is still cached");
        core.run(facts_job(&paths[0]), later);
        assert_eq!(files.calls(), FACTS_CAP + 2, "the oldest made room");
    }

    #[test]
    fn an_unreadable_file_has_no_facts() {
        let files = FakeFiles::with(&[]);
        let mut core = WorkerCore::new(files, Arc::new(FakeDesktop::default()));
        let reply = core.run(facts_job("/nope"), Instant::now());
        assert_eq!(
            reply,
            Reply::Facts {
                term: TerminalId::from(1),
                request: 7,
                facts: None,
                app: None
            }
        );
    }

    #[test]
    fn the_text_app_is_asked_once_and_media_apps_once_per_type() {
        let files = FakeFiles::with(&[
            ("/a.txt", Some(text())),
            ("/b.txt", Some(text())),
            ("/c.png", Some(png())),
        ]);
        let desktop = FakeDesktop::default();
        desktop.apps.lock().expect("apps lock").extend([
            ("text/plain".to_owned(), app("org.kde.kate.desktop", "Kate")),
            (
                "image/png".to_owned(),
                app("org.kde.gwenview.desktop", "Gwenview"),
            ),
        ]);
        let mut core = WorkerCore::new(files, Arc::new(desktop.clone()));
        let now = Instant::now();
        let app_of = |r: Reply| match r {
            Reply::Facts { app, .. } => app.map(|a| a.name),
            Reply::Opened { .. } => panic!("a facts reply"),
        };
        for path in ["/a.txt", "/b.txt", "/a.txt"] {
            assert_eq!(app_of(core.run(facts_job(path), now)), Some("Kate".into()));
        }
        for _ in 0..2 {
            assert_eq!(
                app_of(core.run(facts_job("/c.png"), now)),
                Some("Gwenview".into())
            );
        }
        let asked: Vec<_> = desktop
            .calls()
            .into_iter()
            .map(|c| format!("{c:?}"))
            .collect();
        assert_eq!(
            asked,
            [r#"DefaultApp("text/plain")"#, r#"DefaultApp("image/png")"#]
        );
    }

    #[test]
    fn only_the_newest_file_check_runs() {
        let mut jobs = vec![facts_job("/a"), facts_job("/b"), facts_job("/c")];
        prune_superseded(&mut jobs);
        assert_eq!(jobs, [facts_job("/c")]);
    }

    /// The outcome of opening `open` from a link.
    fn open_with(core: &mut WorkerCore, open: Open) -> Result<(), String> {
        let job = Job::Open {
            open,
            origin: Origin::Link,
        };
        match core.run(job, Instant::now()) {
            Reply::Opened { result, .. } => result,
            Reply::Facts { .. } => panic!("an open reply"),
        }
    }

    #[test]
    fn only_web_addresses_reach_the_desktop() {
        let desktop = FakeDesktop::default();
        let mut core = WorkerCore::new(FakeFiles::with(&[]), Arc::new(desktop.clone()));
        for url in ["https://a.example/", "HTTP://a.example/"] {
            assert_eq!(open_with(&mut core, Open::Url(url.into())), Ok(()));
        }
        for url in [
            "ssh://box",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https://",
        ] {
            assert!(
                open_with(&mut core, Open::Url(url.into())).is_err(),
                "{url}"
            );
        }
        assert_eq!(
            desktop.calls(),
            [
                DesktopCall::Url("https://a.example/".into()),
                DesktopCall::Url("HTTP://a.example/".into())
            ]
        );
    }

    #[test]
    fn a_file_is_checked_again_before_it_opens() {
        let other = FileFacts {
            kind: FileKind::Other,
            mime: None,
        };
        let files = FakeFiles::with(&[("/a.png", Some(png())), ("/x", Some(other))]);
        let desktop = FakeDesktop::default();
        let mut core = WorkerCore::new(files.clone(), Arc::new(desktop.clone()));
        let now = Instant::now();
        // Cached by a hover's check: the open reads it again all the same.
        core.run(facts_job("/a.png"), now);
        let png_at = |path: &str| Open::Path {
            path: path.into(),
            kind: FileKind::Image,
        };
        assert_eq!(open_with(&mut core, png_at("/a.png")), Ok(()));
        assert_eq!(files.calls(), 2, "read again at the click");
        // Never an `Other` file, whatever the caller says; nor one whose kind changed.
        let as_other = Open::Path {
            path: "/x".into(),
            kind: FileKind::Other,
        };
        assert!(open_with(&mut core, as_other).is_err());
        assert!(open_with(&mut core, png_at("/x")).is_err());
        let editor = Open::Editor {
            argv: vec!["gedit".into(), "/a.png".into()],
            file: "/a.png".into(),
        };
        assert!(open_with(&mut core, editor).is_err(), "not a text file");
        assert_eq!(
            desktop.calls(),
            [
                DesktopCall::DefaultApp("image/png".into()),
                DesktopCall::Path("/a.png".into())
            ]
        );
    }

    #[test]
    fn an_open_with_no_worker_fails_at_once() {
        let (not_run, replies) = unbounded();
        let mut worker = LinkWorker {
            mode: Mode::Off,
            replies,
            not_run,
        };
        worker.send(facts_job("/a.txt"));
        let open = Open::Url("https://a.example/".into());
        worker.send(Job::Open {
            open: open.clone(),
            origin: Origin::UserGuides,
        });
        assert_eq!(
            worker.try_recv(),
            Some(Reply::Opened {
                open,
                origin: Origin::UserGuides,
                result: Err("Jetty's link worker is not running".into())
            })
        );
        assert_eq!(worker.try_recv(), None, "a file check needs no answer");
    }

    #[test]
    fn the_thread_answers_and_wakes_the_window() {
        let files = FakeFiles::with(&[("/a.txt", Some(text()))]);
        let (woke_tx, woke) = unbounded();
        let mut worker = LinkWorker::spawn(files, Arc::new(FakeDesktop::default()), move || {
            let _ = woke_tx.send(());
        });
        worker.send(facts_job("/a.txt"));
        woke.recv_timeout(Duration::from_secs(10))
            .expect("the worker woke the window");
        let Some(Reply::Facts { facts, .. }) = worker.try_recv() else {
            panic!("a reply is waiting once the window is woken");
        };
        assert_eq!(facts, Some(text()));
    }
}
