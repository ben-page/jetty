//! Saving menu choices (tab style, tab position, and the font size on request) to the config file,
//! and every read of that file the window applies.
//!
//! The file work runs on its own thread, never the UI thread. A change is
//! written [`SAVE_DELAY`] after the last one, so a burst of changes writes
//! once. The same thread is the window's only reader of the file: the
//! watcher only signals ([`watch_file`]), and every read, a reload's or a
//! Save's read-back, reaches the window as a [`FileRead`] on one channel, in
//! the order the reads were made. Reads never overlap, so the last one the
//! window applies is the newest file (#337). A reload of our own write
//! applies the values the UI already shows; a reload never calls `save`, so
//! there is no loop.

use std::io;
use std::mem::discriminant;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use jetty_config::{
    ConfigError, Loaded, SettingChange, SettingEdit, Settings, Watcher, load, write_setting,
    write_settings,
};

/// How long after the last change the file is written.
const SAVE_DELAY: Duration = Duration::from_millis(500);

/// The settings whose saves [`SettingsWriter::is_pending`] tracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PendingSetting {
    FontSize,
    TabStyle,
    TabPosition,
    ActivityPanelWidth,
    ActivityPanelOpen,
}

/// Changes queued or being written, per setting.
#[derive(Default)]
struct Pending {
    font_size: AtomicUsize,
    tab_style: AtomicUsize,
    tab_position: AtomicUsize,
    activity_panel_width: AtomicUsize,
    activity_panel_open: AtomicUsize,
    /// Variants this crate does not know yet (`SettingChange` is `#[non_exhaustive]`).
    /// Nothing reads it, so an unknown setting can hold back no other one.
    other: AtomicUsize,
}

impl Pending {
    fn counter(&self, change: &SettingChange) -> &AtomicUsize {
        match change {
            SettingChange::FontSize(_) => &self.font_size,
            SettingChange::TabStyle(_) => &self.tab_style,
            SettingChange::TabPosition(_) => &self.tab_position,
            SettingChange::ActivityPanelWidth(_) => &self.activity_panel_width,
            SettingChange::ActivityPanelOpen(_) => &self.activity_panel_open,
            _ => &self.other,
        }
    }
}

/// Whether a reload must keep the UI's value of `s`: a write is `queued`, or
/// the panel edge is being dragged (`dragging`) and the width is not saved
/// until release.
pub(super) fn held_during_drag(s: PendingSetting, queued: bool, dragging: bool) -> bool {
    queued || (dragging && s == PendingSetting::ActivityPanelWidth)
}

/// One read of the config file by the writer thread, sent to the window in
/// the order the reads were made.
#[derive(Debug)]
pub(super) enum FileRead {
    /// The watcher saw the file change.
    Reload(Loaded),
    /// The settings dialog's Save was answered.
    Saved(SaveOutcome),
}

/// What became of a Save. Either way it carries the file as read after the
/// write, with its errors like any reload's.
#[derive(Debug)]
pub(super) enum SaveOutcome {
    /// Written; the file read back after the write.
    Written(Loaded),
    /// Not written: why, and the file read again after the failure.
    Failed { error: ConfigError, file: Loaded },
}

/// What the writer thread is asked to do.
enum Job {
    /// A menu choice, written after [`SAVE_DELAY`] with the others.
    Change(SettingChange),
    /// The settings dialog's Save: written at once, then read back and
    /// answered.
    Batch(Vec<SettingEdit>),
    /// The watcher saw the file change: read it and send it at once.
    Reload,
    /// The window is closing: write what is queued and end.
    Stop,
}

/// Writes setting changes to the config file on its own thread, and reads
/// the file for the window ([`FileRead`]).
pub(super) struct SettingsWriter {
    tx: mpsc::Sender<Job>,
    pending: Arc<Pending>,
    errors: Arc<Mutex<Vec<ConfigError>>>,
    thread: Option<JoinHandle<()>>,
}

impl SettingsWriter {
    /// Starts the `jetty-config-write` thread. Its reads go to `reads`, the
    /// first loading over `base` (the settings the window started on) and
    /// each later one over the one before, as [`jetty_config::watch`] does.
    /// `wake` is asked to repaint on each read sent and when a write fails,
    /// so the outcome reaches the screen.
    pub(super) fn start(
        path: PathBuf,
        base: Settings,
        reads: Sender<FileRead>,
        wake: egui::Context,
    ) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Job>();
        let errors = Arc::new(Mutex::new(Vec::new()));
        let pending = Arc::new(Pending::default());
        let worker = Worker {
            path,
            last: base,
            reads,
            wake,
            errors: Arc::clone(&errors),
            pending: Arc::clone(&pending),
        };
        let thread = std::thread::Builder::new()
            .name("jetty-config-write".to_owned())
            .spawn(move || worker.run(&rx))?;
        Ok(Self {
            tx,
            errors,
            pending,
            thread: Some(thread),
        })
    }

    /// Queues a change; the write happens off this thread.
    pub(super) fn save(&self, change: SettingChange) {
        self.pending.counter(&change).fetch_add(1, Ordering::AcqRel);
        if let Err(mpsc::SendError(Job::Change(change))) = self.tx.send(Job::Change(change)) {
            self.pending.counter(&change).fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Queues `edits` as one write, after the changes already queued and
    /// without the save delay; the outcome comes as a [`FileRead::Saved`].
    /// False if the writer thread is gone, so nothing will answer.
    #[must_use]
    pub(super) fn save_batch(&self, edits: Vec<SettingEdit>) -> bool {
        self.tx.send(Job::Batch(edits)).is_ok()
    }

    /// What the watcher calls on a change: asks the writer thread to read
    /// the file, after any Save already queued but ahead of menu choices
    /// still waiting out [`SAVE_DELAY`] (the reload path holds those back,
    /// `hold_pending`).
    pub(super) fn reloader(&self) -> impl Fn() + Send + 'static {
        let tx = self.tx.clone();
        move || {
            // A writer that has stopped wants no reads.
            let _ = tx.send(Job::Reload);
        }
    }

    /// Whether a change to `s` is queued or being written.
    pub(super) fn is_pending(&self, s: PendingSetting) -> bool {
        let counter = match s {
            PendingSetting::FontSize => &self.pending.font_size,
            PendingSetting::TabStyle => &self.pending.tab_style,
            PendingSetting::TabPosition => &self.pending.tab_position,
            PendingSetting::ActivityPanelWidth => &self.pending.activity_panel_width,
            PendingSetting::ActivityPanelOpen => &self.pending.activity_panel_open,
        };
        counter.load(Ordering::Acquire) > 0
    }

    /// The write errors since the last call.
    pub(super) fn take_errors(&self) -> Vec<ConfigError> {
        self.errors
            .lock()
            .map_or_default(|mut e| std::mem::take(&mut *e))
    }
}

impl Drop for SettingsWriter {
    /// Flushes what is pending before the process exits (the one wait on the
    /// UI thread, at shutdown). Asks with [`Job::Stop`], not by hanging up:
    /// the watcher's [`Self::reloader`] holds a sender too.
    fn drop(&mut self) {
        let _ = self.tx.send(Job::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The `jetty-config-write` thread's state: the file, the base its next
/// load reads over, and where its reads and write errors go.
struct Worker {
    path: PathBuf,
    /// The last load's settings: a key that fails in the next keeps its
    /// value here.
    last: Settings,
    reads: Sender<FileRead>,
    wake: egui::Context,
    errors: Arc<Mutex<Vec<ConfigError>>>,
    pending: Arc<Pending>,
}

impl Worker {
    /// Runs the jobs in order until [`Job::Stop`] (or every sender is gone),
    /// writing what is queued before it ends.
    fn run(mut self, jobs: &mpsc::Receiver<Job>) {
        while let Ok(first) = jobs.recv() {
            let mut changes = Vec::new();
            let mut batch = None;
            let mut stop = false;
            match first {
                Job::Change(c) => changes.push(c),
                Job::Batch(edits) => batch = Some(edits),
                Job::Reload => {
                    self.reload();
                    continue;
                }
                Job::Stop => return,
            }
            // A batch ends the wait: its changes queued before it are
            // written first, and nothing waits for the delay. A reload does
            // not: it is read and sent at once, and the reload path holds
            // the UI's values for the changes still queued (`hold_pending`).
            let mut deadline = Instant::now() + SAVE_DELAY;
            while batch.is_none() {
                match jobs.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(Job::Change(c)) => {
                        changes.push(c);
                        deadline = Instant::now() + SAVE_DELAY;
                    }
                    Ok(Job::Batch(edits)) => batch = Some(edits),
                    Ok(Job::Reload) => self.reload(),
                    Err(RecvTimeoutError::Timeout) => break,
                    Ok(Job::Stop) | Err(RecvTimeoutError::Disconnected) => {
                        stop = true;
                        break;
                    }
                }
            }
            self.write_changes(changes);
            if let Some(edits) = batch {
                self.write_batch(&edits);
            }
            if stop {
                return;
            }
        }
    }

    /// Writes the menu choices, the last of each kind, then marks them no
    /// longer pending.
    fn write_changes(&self, changes: Vec<SettingChange>) {
        let queued = changes.clone();
        for change in coalesce(changes) {
            if let Err(e) = write_setting(&self.path, &change) {
                tracing::warn!(error = %e, "settings not saved");
                if let Ok(mut errs) = self.errors.lock() {
                    errs.push(e);
                }
                self.wake.request_repaint();
            }
        }
        // Only now is the file current: a reload before this would show an
        // older value than the UI's.
        for change in &queued {
            self.pending.counter(change).fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Writes a Save's edits and answers with the file read after it,
    /// whether or not the write succeeded.
    fn write_batch(&mut self, edits: &[SettingEdit]) {
        let outcome = match write_settings(&self.path, edits) {
            Ok(()) => {
                let file = self.load();
                for e in &file.errors {
                    tracing::warn!(error = %e, "settings saved; the file read back has an error");
                }
                SaveOutcome::Written(file)
            }
            Err(error) => {
                tracing::warn!(error = %error, "settings not saved");
                SaveOutcome::Failed {
                    error,
                    file: self.load(),
                }
            }
        };
        self.send(FileRead::Saved(outcome));
    }

    /// Reads the file for the watcher and sends it.
    fn reload(&mut self) {
        let loaded = self.load();
        self.send(FileRead::Reload(loaded));
    }

    /// Reads the file over the last read, which it then becomes.
    fn load(&mut self) -> Loaded {
        let loaded = load(&self.path, &self.last);
        self.last.clone_from(&loaded.settings);
        loaded
    }

    fn send(&self, read: FileRead) {
        // The window may have closed; nobody then wants the read.
        let _ = self.reads.send(read);
        self.wake.request_repaint();
    }
}

/// Watches the config file for the window; `None` (logged) when the watch
/// cannot start. With a writer the watcher only signals, and the writer
/// reads the file: its reads and its Saves' read-backs then share one
/// ordered channel. Without one (its thread did not start) the window
/// writes nothing, so no read can race a write of its own: the watcher reads
/// the file itself, over `base`, and sends on `reads`, which keeps live
/// reload.
pub(super) fn watch_file(
    path: &Path,
    writer: Option<&SettingsWriter>,
    base: Settings,
    reads: Sender<FileRead>,
    wake: egui::Context,
) -> Option<Watcher> {
    let watched = match writer {
        Some(w) => jetty_config::watch_changes(path, w.reloader()),
        None => jetty_config::watch(path, base, move |loaded| {
            let _ = reads.send(FileRead::Reload(loaded));
            wake.request_repaint();
        }),
    };
    watched
        .inspect_err(|e| tracing::warn!(error = %e, "settings will not reload live"))
        .ok()
}

/// The reloaded settings to apply: a value with a save still pending keeps
/// what the UI last saw, because the file holds an older choice than the one
/// on screen. Edits made by hand while nothing is pending pass through.
pub(super) fn hold_pending(
    mut new: Settings,
    old: &Settings,
    pending: impl Fn(PendingSetting) -> bool,
) -> Settings {
    if pending(PendingSetting::FontSize) {
        new.font.size_px = old.font.size_px;
    }
    if pending(PendingSetting::TabStyle) {
        new.tabs.style = old.tabs.style;
    }
    if pending(PendingSetting::TabPosition) {
        new.tabs.position = old.tabs.position;
    }
    if pending(PendingSetting::ActivityPanelWidth) {
        new.activity_panel.width_px = old.activity_panel.width_px;
    }
    if pending(PendingSetting::ActivityPanelOpen) {
        new.activity_panel.open_for_agents = old.activity_panel.open_for_agents;
    }
    new
}

/// Keeps the last change of each kind, in the order the kinds first appeared.
fn coalesce(changes: Vec<SettingChange>) -> Vec<SettingChange> {
    let mut out: Vec<SettingChange> = Vec::new();
    for c in changes {
        match out
            .iter_mut()
            .find(|o| discriminant(*o) == discriminant(&c))
        {
            Some(slot) => *slot = c,
            None => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests;
