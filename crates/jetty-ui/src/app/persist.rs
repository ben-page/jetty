//! Saving menu choices (tab style, tab position, and the font size on request) to the config file.
//!
//! The file work runs on its own thread, never the UI thread. A change is
//! written [`SAVE_DELAY`] after the last one, so a burst of changes writes
//! once. The watcher reloads the file after our write and applies the values
//! the UI already shows; a reload never calls `save`, so there is no loop.
//! The settings dialog's Save does not wait for the watcher: its reply
//! carries the file as read back after the write.

use std::io;
use std::mem::discriminant;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use jetty_config::{
    ConfigError, Loaded, SettingChange, SettingEdit, Settings, load, write_setting, write_settings,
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
}

/// Changes queued or being written, per setting.
#[derive(Default)]
struct Pending {
    font_size: AtomicUsize,
    tab_style: AtomicUsize,
    tab_position: AtomicUsize,
    activity_panel_width: AtomicUsize,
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

/// The answer to a Save: the write's outcome and, after a good write, the
/// file read back over the Save's base, with its errors like any reload's.
pub(super) type SaveReply = Result<Loaded, ConfigError>;

/// What the writer thread is asked to do.
enum Job {
    /// A menu choice, written after [`SAVE_DELAY`] with the others.
    Change(SettingChange),
    /// The settings dialog's Save: written at once, read back over the
    /// settings (its base: a key that fails keeps its value there), then
    /// answered.
    Batch(Vec<SettingEdit>, Box<Settings>, mpsc::Sender<SaveReply>),
}

/// Writes setting changes to the config file on its own thread.
pub(super) struct SettingsWriter {
    tx: Option<mpsc::Sender<Job>>,
    pending: Arc<Pending>,
    errors: Arc<Mutex<Vec<ConfigError>>>,
    thread: Option<JoinHandle<()>>,
}

impl SettingsWriter {
    /// Starts the `jetty-config-write` thread. `wake` is asked to repaint
    /// when a write fails and when a batch is answered, so the outcome reaches
    /// the screen.
    pub(super) fn start(path: PathBuf, wake: egui::Context) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Job>();
        let errors = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&errors);
        let pending = Arc::new(Pending::default());
        let done = Arc::clone(&pending);
        let thread = std::thread::Builder::new()
            .name("jetty-config-write".to_owned())
            .spawn(move || {
                // Ends when the writer is dropped, after writing what is pending.
                while let Ok(first) = rx.recv() {
                    let mut changes = Vec::new();
                    let mut batch = None;
                    let mut closed = false;
                    match first {
                        Job::Change(c) => changes.push(c),
                        Job::Batch(edits, base, reply) => batch = Some((edits, base, reply)),
                    }
                    // A batch ends the wait: its changes queued before it are
                    // written first, and nothing waits for the delay.
                    while batch.is_none() {
                        match rx.recv_timeout(SAVE_DELAY) {
                            Ok(Job::Change(c)) => changes.push(c),
                            Ok(Job::Batch(edits, base, reply)) => {
                                batch = Some((edits, base, reply));
                            }
                            Err(RecvTimeoutError::Timeout) => break,
                            Err(RecvTimeoutError::Disconnected) => {
                                closed = true;
                                break;
                            }
                        }
                    }
                    let queued = changes.clone();
                    for change in coalesce(changes) {
                        if let Err(e) = write_setting(&path, &change) {
                            tracing::warn!(error = %e, "settings not saved");
                            if let Ok(mut errs) = sink.lock() {
                                errs.push(e);
                            }
                            wake.request_repaint();
                        }
                    }
                    // Only now is the file current: a reload before this
                    // would show an older value than the UI's.
                    for change in &queued {
                        done.counter(change).fetch_sub(1, Ordering::AcqRel);
                    }
                    if let Some((edits, base, reply)) = batch {
                        // Read back here, not on the UI thread, so the
                        // window applies what was written without a watcher.
                        let result = write_settings(&path, &edits).map(|()| load(&path, &base));
                        match &result {
                            Err(e) => tracing::warn!(error = %e, "settings not saved"),
                            Ok(loaded) => {
                                for e in &loaded.errors {
                                    tracing::warn!(error = %e, "settings saved; the file read back has an error");
                                }
                            }
                        }
                        // The window may have closed; nobody then wants the
                        // answer.
                        let _ = reply.send(result);
                        wake.request_repaint();
                    }
                    if closed {
                        return;
                    }
                }
            })?;
        Ok(Self {
            tx: Some(tx),
            errors,
            pending,
            thread: Some(thread),
        })
    }

    /// Queues a change; the write happens off this thread.
    pub(super) fn save(&self, change: SettingChange) {
        if let Some(tx) = &self.tx {
            self.pending.counter(&change).fetch_add(1, Ordering::AcqRel);
            if let Err(mpsc::SendError(Job::Change(change))) = tx.send(Job::Change(change)) {
                self.pending.counter(&change).fetch_sub(1, Ordering::AcqRel);
            }
        }
    }

    /// Queues `edits` as one write, after the changes already queued and
    /// without the save delay. The receiver gets the outcome once, with the
    /// file read back over `base` after a good write; if the writer thread is
    /// gone it gets a disconnect instead.
    pub(super) fn save_batch(
        &self,
        edits: Vec<SettingEdit>,
        base: Settings,
    ) -> mpsc::Receiver<SaveReply> {
        let (reply, rx) = mpsc::channel();
        if let Some(tx) = &self.tx {
            // A failed send drops the reply sender, which is the disconnect.
            let _ = tx.send(Job::Batch(edits, Box::new(base), reply));
        }
        rx
    }

    /// Whether a change to `s` is queued or being written.
    pub(super) fn is_pending(&self, s: PendingSetting) -> bool {
        let counter = match s {
            PendingSetting::FontSize => &self.pending.font_size,
            PendingSetting::TabStyle => &self.pending.tab_style,
            PendingSetting::TabPosition => &self.pending.tab_position,
            PendingSetting::ActivityPanelWidth => &self.pending.activity_panel_width,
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
    /// UI thread, at shutdown).
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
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
mod tests {
    use jetty_config::{SettingEdit, SettingValue, TabPosition, TabStyle, entry};

    use super::*;

    #[test]
    fn a_pending_save_holds_the_reloaded_value_back() {
        let old = Settings::default();
        let mut new = old.clone();
        new.font.size_px += 3.0;
        new.tabs.style = TabStyle::Wrap;
        let held = hold_pending(new.clone(), &old, |s| {
            s == PendingSetting::FontSize || s == PendingSetting::TabStyle
        });
        assert_eq!(held, old);
        // Nothing pending: a hand edit applies.
        assert_eq!(hold_pending(new.clone(), &old, |_| false), new);
        // Each setting is held on its own.
        let held = hold_pending(new.clone(), &old, |s| s == PendingSetting::FontSize);
        assert_eq!(held.font.size_px, old.font.size_px);
        assert_eq!(held.tabs.style, TabStyle::Wrap);
    }

    #[test]
    fn a_pending_position_save_holds_the_reloaded_value_back() {
        let old = Settings::default();
        let mut new = old.clone();
        new.tabs.position = TabPosition::Bottom;
        let held = hold_pending(new.clone(), &old, |s| s == PendingSetting::TabPosition);
        assert_eq!(held.tabs.position, TabPosition::Top);
        // Nothing pending: a hand edit applies.
        assert_eq!(hold_pending(new.clone(), &old, |_| false), new);
        // The style's pending flag does not hold the position.
        let held = hold_pending(new, &old, |s| s == PendingSetting::TabStyle);
        assert_eq!(held.tabs.position, TabPosition::Bottom);
    }

    #[test]
    fn a_pending_panel_width_holds_the_reloaded_value_back() {
        let mut old = Settings::default();
        old.activity_panel.width_px = 360.0;
        let mut new = old.clone();
        new.activity_panel.width_px = 500.0;
        let held = hold_pending(new.clone(), &old, |s| {
            s == PendingSetting::ActivityPanelWidth
        });
        assert_eq!(held.activity_panel.width_px, 360.0);
        let held = hold_pending(new, &old, |_| false);
        assert_eq!(held.activity_panel.width_px, 500.0);
    }

    #[test]
    fn the_writer_reports_a_save_pending_until_the_file_is_written() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let w = SettingsWriter::start(path.clone(), egui::Context::default()).expect("start");
        assert!(!w.is_pending(PendingSetting::FontSize));
        w.save(SettingChange::FontSize(15.0));
        assert!(w.is_pending(PendingSetting::FontSize));
        assert!(!w.is_pending(PendingSetting::TabStyle));
        assert!(!w.is_pending(PendingSetting::TabPosition));
        assert!(!w.is_pending(PendingSetting::ActivityPanelWidth));
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while w.is_pending(PendingSetting::FontSize) {
            assert!(std::time::Instant::now() < end, "the write never finished");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            std::fs::read_to_string(&path)
                .expect("written")
                .contains("15")
        );
    }

    #[test]
    fn a_saved_panel_width_is_pending_under_its_own_setting_only() {
        let dir = tempfile::tempdir().expect("tempdir");
        let w = SettingsWriter::start(dir.path().join("config.toml"), egui::Context::default())
            .expect("start");
        w.save(SettingChange::ActivityPanelWidth(400.0));
        assert!(w.is_pending(PendingSetting::ActivityPanelWidth));
        assert!(!w.is_pending(PendingSetting::FontSize));
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while w.is_pending(PendingSetting::ActivityPanelWidth) {
            assert!(std::time::Instant::now() < end, "the write never finished");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_panel_drag_holds_the_width_even_with_nothing_queued() {
        let w = PendingSetting::ActivityPanelWidth;
        assert!(held_during_drag(w, false, true));
        assert!(!held_during_drag(w, false, false));
        assert!(held_during_drag(w, true, false));
        assert!(!held_during_drag(PendingSetting::FontSize, false, true));
    }

    fn font_edit() -> SettingEdit {
        entry("font.size_px")
            .expect("catalogue entry")
            .edit(&SettingValue::Float(16.0))
    }

    #[test]
    fn a_batch_replies_after_writing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let w = SettingsWriter::start(path.clone(), egui::Context::default()).expect("start");
        std::fs::write(&path, "[tabs]\nstyle = \"scroll\"\n").expect("seed");
        let rx = w.save_batch(vec![font_edit()], Settings::default());
        let reply = rx.recv_timeout(Duration::from_secs(10)).expect("a reply");
        let text = std::fs::read_to_string(&path).expect("written");
        assert!(text.contains("size_px = 16"), "{text}");
        // The reply carries the whole file as read back after the write.
        let Ok(Loaded {
            settings, errors, ..
        }) = reply
        else {
            panic!("the file read back: {reply:?}");
        };
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(settings.font.size_px.to_bits(), 16.0f32.to_bits());
        assert_eq!(
            settings.tabs.style,
            TabStyle::Scroll,
            "the rest of the file"
        );
        assert_eq!(
            settings,
            jetty_config::load(&path, &Settings::default()).settings
        );
    }

    #[test]
    fn a_batch_replies_with_the_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let bad = "[font\nsize_px = \n";
        std::fs::write(&path, bad).expect("seed");
        let w = SettingsWriter::start(path.clone(), egui::Context::default()).expect("start");
        let rx = w.save_batch(vec![font_edit()], Settings::default());
        let reply = rx.recv_timeout(Duration::from_secs(10)).expect("a reply");
        assert!(matches!(reply, Err(ConfigError::Parse { .. })), "{reply:?}");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), bad);
    }

    #[test]
    fn coalesce_keeps_the_last_of_each_kind() {
        let got = coalesce(vec![
            SettingChange::FontSize(15.0),
            SettingChange::TabStyle(TabStyle::Scroll),
            SettingChange::FontSize(16.0),
            SettingChange::TabPosition(TabPosition::Bottom),
            SettingChange::TabStyle(TabStyle::Wrap),
            SettingChange::TabPosition(TabPosition::Top),
            SettingChange::FontSize(17.0),
        ]);
        assert_eq!(
            got,
            vec![
                SettingChange::FontSize(17.0),
                SettingChange::TabStyle(TabStyle::Wrap),
                SettingChange::TabPosition(TabPosition::Top),
            ]
        );
    }
}
