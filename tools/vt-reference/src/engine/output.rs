//! The host-bound output of rio-vt and alacritty: their listeners push into one shared queue.

use std::mem;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use vt_diff::engine::Output;
use vt_diff::spec::escape;

/// A queue an engine's event listener writes to and its adapter drains.
#[derive(Clone, Default)]
pub(super) struct SharedOutput(Arc<Mutex<Vec<Output>>>);

impl SharedOutput {
    fn queue(&self) -> MutexGuard<'_, Vec<Output>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn reply(&self, text: String) {
        self.queue().push(Output::Reply(text.into_bytes()));
    }

    pub(super) fn bell(&self) {
        self.queue().push(Output::Event("bell".into()));
    }

    /// An empty title is a reset, as `jetty-term` treats it.
    pub(super) fn title(&self, title: &str) {
        let text = if title.is_empty() {
            "title-reset".to_owned()
        } else {
            format!("title {}", escape(title.as_bytes()))
        };
        self.queue().push(Output::Event(text));
    }

    pub(super) fn title_reset(&self) {
        self.queue().push(Output::Event("title-reset".into()));
    }

    pub(super) fn take(&self) -> Vec<Output> {
        mem::take(&mut *self.queue())
    }
}
