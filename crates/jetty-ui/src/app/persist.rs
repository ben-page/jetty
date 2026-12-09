//! Saving View-menu choices (tab style, tab position, and the font size on request) to the config file.
//!
//! The file work runs on its own thread, never the UI thread. A change is
//! written [`SAVE_DELAY`] after the last one, so a burst of changes writes
//! once. The watcher reloads the file after our write and applies the values
//! the UI already shows; a reload never calls `save`, so there is no loop.

use std::io;
use std::mem::discriminant;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use jetty_config::{ConfigError, SettingChange, Settings, write_setting};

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

/// Writes setting changes to the config file on its own thread.
pub(super) struct SettingsWriter {
    tx: Option<mpsc::Sender<SettingChange>>,
    pending: Arc<Pending>,
    errors: Arc<Mutex<Vec<ConfigError>>>,
    thread: Option<JoinHandle<()>>,
}

impl SettingsWriter {
    /// Starts the `jetty-config-write` thread. `wake` is asked to repaint
    /// only when a write fails, so the error reaches the screen.
    pub(super) fn start(path: PathBuf, wake: egui::Context) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel::<SettingChange>();
        let errors = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&errors);
        let pending = Arc::new(Pending::default());
        let done = Arc::clone(&pending);
        let thread = std::thread::Builder::new()
            .name("jetty-config-write".to_owned())
            .spawn(move || {
                // Ends when the writer is dropped, after writing what is pending.
                while let Ok(first) = rx.recv() {
                    let mut batch = vec![first];
                    let closed = loop {
                        match rx.recv_timeout(SAVE_DELAY) {
                            Ok(c) => batch.push(c),
                            Err(RecvTimeoutError::Timeout) => break false,
                            Err(RecvTimeoutError::Disconnected) => break true,
                        }
                    };
                    let queued = batch.clone();
                    for change in coalesce(batch) {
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
            if let Err(e) = tx.send(change) {
                self.pending.counter(&e.0).fetch_sub(1, Ordering::AcqRel);
            }
        }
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
    use jetty_config::{TabPosition, TabStyle};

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
