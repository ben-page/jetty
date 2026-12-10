//! The window's link worker: a thread that does what links need from the file system and the desktop,
//! so none of it runs on the UI thread. It checks and sniffs files (through a [`FileReader`], cached by
//! path for [`FACTS_TTL`]) and names the desktop's apps (through a [`Desktop`]: the default
//! `text/plain` app once, a media type's default app once per type).
//!
//! The window sends [`Job`]s and drains [`Reply`]s each frame; the thread wakes the window after each
//! reply. Every `Desktop` call the window makes goes through here: opening a link or the user guides
//! is a [`Job::Open`], and its outcome comes back as a [`Reply::Opened`]. Before a file opens the
//! worker checks it again ([`Open`]), so a file deleted or changed since its hover fails with an error
//! instead of opening; a text file reaches the desktop opener only if it is no script, `.desktop`
//! file or executable, and its type's default app is the text app ([`desktop_refusal`]). A terminal editor's tab is checked here too, and the
//! window sends its `Launch` on the reply.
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
use jetty_preview::{FileFacts, FileKind, FileReader, desktop_refusal, media_desktop_refusal};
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
    /// A terminal editor's `argv` on the text file `file`, for a new tab in `term`'s folder. The
    /// worker only checks `file` again (as for [`Open::Path`]); on success the window sends the
    /// `Launch`.
    InTab {
        /// Program and arguments, `file` one of them.
        argv: Vec<String>,
        /// The text file.
        file: String,
        /// The clicked terminal, whose folder the tab starts in.
        term: TerminalId,
    },
}

impl Open {
    /// What a failure's notice names: the address or the file.
    pub(super) fn target(&self) -> &str {
        match self {
            Self::Url(url) => url,
            Self::Path { path, .. } => path,
            Self::Editor { file, .. } | Self::InTab { file, .. } => file,
        }
    }
}

/// Why a [`Job::Open`] did not open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum OpenFailure {
    /// It failed; the error's text.
    Failed(String),
    /// A file the desktop opener could run (a script, a `.desktop` file, an executable): never handed
    /// to it. `text`: a text file, which an editor may open instead.
    NotForDesktop {
        /// It is a text file.
        text: bool,
    },
}

impl From<io::Error> for OpenFailure {
    fn from(e: io::Error) -> Self {
        Self::Failed(e.to_string())
    }
}

impl std::fmt::Display for OpenFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Failed(e) => f.write_str(e),
            Self::NotForDesktop { .. } => f.write_str("Jetty won't hand it to the desktop"),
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
        /// Why it did not open, when it did not.
        result: Result<(), OpenFailure>,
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
                result: Err(OpenFailure::Failed(
                    "Jetty's link worker is not running".to_owned(),
                )),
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
                let result = self.open(&open, now);
                Reply::Opened {
                    open,
                    origin,
                    result,
                }
            }
        }
    }

    /// Opens `open` on the desktop, a file only once checked again at `now`. An `InTab` is only
    /// checked: the window launches it.
    fn open(&mut self, open: &Open, now: Instant) -> Result<(), OpenFailure> {
        match open {
            Open::Url(url) if is_web_url(url) => Ok(self.desktop.open_url(url)?),
            Open::Url(_) => Err(OpenFailure::Failed(
                "Jetty opens http and https addresses only".to_owned(),
            )),
            Open::Path { path, kind } => {
                self.check_again(path, *kind, now)?;
                match kind {
                    FileKind::Text => self.check_for_desktop(path)?,
                    FileKind::Image | FileKind::Audio | FileKind::Video => {
                        self.check_media_for_desktop(path, *kind)?;
                    }
                    FileKind::Folder | FileKind::Other => {}
                }
                Ok(self.desktop.open_path(Path::new(path))?)
            }
            Open::Editor { argv, file } => {
                self.check_again(file, FileKind::Text, now)?;
                Ok(self.desktop.spawn_detached(argv)?)
            }
            Open::InTab { file, .. } => Ok(self.check_again(file, FileKind::Text, now)?),
        }
    }

    /// Requires the text file `path` to be safe for the desktop opener: no execute bit, no `#!`,
    /// no `.desktop` name or `[Desktop Entry]` line, and an `xdg-mime` type whose default app is the
    /// default `text/plain` app (asked afresh for the file's type; `text/plain`'s is the cached one);
    /// no answer from `xdg-mime` refuses ([`desktop_refusal`]).
    fn check_for_desktop(&mut self, path: &str) -> Result<(), OpenFailure> {
        let head = self
            .files
            .head(Path::new(path))
            .map_err(|e| OpenFailure::Failed(e.to_string()))?
            .ok_or_else(|| OpenFailure::Failed("it is no longer there".to_owned()))?;
        let file_type = self.desktop.file_type(Path::new(path));
        // Not cached: a stale answer for the file's type could hand it to an app that runs it.
        let type_app = file_type
            .as_deref()
            .and_then(|t| self.desktop.default_app(t));
        let text_app = self.default_app("text/plain");
        let name = Path::new(path)
            .file_name()
            .map_or_else(Default::default, |n| n.to_string_lossy());
        match desktop_refusal(
            head.mode,
            &head.head,
            &name,
            file_type.as_deref(),
            type_app.as_ref().map(|a| a.id.as_str()),
            text_app.as_ref().map(|a| a.id.as_str()),
        ) {
            None => Ok(()),
            Some(why) => {
                tracing::debug!(?why, "a text file was not handed to the desktop");
                Err(OpenFailure::NotForDesktop { text: true })
            }
        }
    }

    /// Requires the image, audio or video file `path` (sniffed as `kind`) to be safe for the desktop
    /// opener: no `.desktop` name, and an `xdg-mime` type of `kind`'s own top type, not
    /// `image/svg+xml`; no answer from `xdg-mime` refuses ([`media_desktop_refusal`]). No execute-bit
    /// check (FAT and NTFS mark every file so).
    fn check_media_for_desktop(&self, path: &str, kind: FileKind) -> Result<(), OpenFailure> {
        let file_type = self.desktop.file_type(Path::new(path));
        let name = Path::new(path)
            .file_name()
            .map_or_else(Default::default, |n| n.to_string_lossy());
        match media_desktop_refusal(kind, &name, file_type.as_deref()) {
            None => Ok(()),
            Some(why) => {
                tracing::debug!(?why, "a media file was not handed to the desktop");
                Err(OpenFailure::NotForDesktop { text: false })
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
        self.default_app(mime)
    }

    /// The desktop's default app for `mime`, asked once per type.
    fn default_app(&mut self, mime: &str) -> Option<DesktopApp> {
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
mod tests;
