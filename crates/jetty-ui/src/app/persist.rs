//! Saving View-menu choices (tab style, font size) to the config file.
//!
//! The file work runs on its own thread, never the UI thread. A change is
//! written [`SAVE_DELAY`] after the last one, so holding Font Bigger writes
//! once. The watcher reloads the file after our write and applies the values
//! the UI already shows; a reload never calls `save`, so there is no loop.

use std::io;
use std::mem::discriminant;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use jetty_config::{ConfigError, SettingChange, write_setting};

/// How long after the last change the file is written.
const SAVE_DELAY: Duration = Duration::from_millis(500);

/// Writes setting changes to the config file on its own thread.
pub(super) struct SettingsWriter {
    tx: Option<mpsc::Sender<SettingChange>>,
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
                    for change in coalesce(batch) {
                        if let Err(e) = write_setting(&path, &change) {
                            tracing::warn!(error = %e, "settings not saved");
                            if let Ok(mut errs) = sink.lock() {
                                errs.push(e);
                            }
                            wake.request_repaint();
                        }
                    }
                    if closed {
                        return;
                    }
                }
            })?;
        Ok(Self {
            tx: Some(tx),
            errors,
            thread: Some(thread),
        })
    }

    /// Queues a change; the write happens off this thread.
    pub(super) fn save(&self, change: SettingChange) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(change);
        }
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
    use jetty_config::TabStyle;

    use super::*;

    #[test]
    fn coalesce_keeps_the_last_of_each_kind() {
        let got = coalesce(vec![
            SettingChange::FontSize(15.0),
            SettingChange::TabStyle(TabStyle::Scroll),
            SettingChange::FontSize(16.0),
            SettingChange::TabStyle(TabStyle::Wrap),
            SettingChange::FontSize(17.0),
        ]);
        assert_eq!(
            got,
            vec![
                SettingChange::FontSize(17.0),
                SettingChange::TabStyle(TabStyle::Wrap),
            ]
        );
    }
}
