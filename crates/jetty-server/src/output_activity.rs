//! Per-terminal output counters for status sampling.
//!
//! A PTY reader bumps its terminal's counter once per batch (one relaxed
//! atomic increment under a read lock: no allocation, no channel send, no
//! clock read). The router samples the counters on its poll and turns a
//! change into one `StatusInput::Output`, however much output arrived.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use jetty_core::TerminalId;
use parking_lot::RwLock;

/// Output counters of the live terminals.
#[derive(Default)]
pub(crate) struct OutputActivity {
    counters: RwLock<HashMap<TerminalId, Arc<AtomicU64>>>,
}

impl OutputActivity {
    /// Starts counting `t`'s output (from zero).
    pub(crate) fn register(&self, t: TerminalId) {
        self.counters.write().insert(t, Arc::new(AtomicU64::new(0)));
    }

    /// Stops counting `t`'s output.
    pub(crate) fn forget(&self, t: TerminalId) {
        self.counters.write().remove(&t);
    }

    /// Notes a batch of output from `t`; nothing for a terminal not
    /// registered. Called from the PTY reader: never blocks for long (the
    /// write lock is taken only to register or forget a terminal).
    pub(crate) fn bump(&self, t: TerminalId) {
        if let Some(c) = self.counters.read().get(&t) {
            c.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Whether `t` produced output since the count in `last`, which is
    /// updated to the current count. False for a terminal not registered.
    pub(crate) fn changed_since(&self, t: TerminalId, last: &mut u64) -> bool {
        let Some(now) = self
            .counters
            .read()
            .get(&t)
            .map(|c| c.load(Ordering::Relaxed))
        else {
            return false;
        };
        let changed = now != *last;
        *last = now;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bump_on_unregistered_terminal_is_a_noop() {
        let a = OutputActivity::default();
        let (t, other) = (TerminalId::from(1), TerminalId::from(2));
        a.bump(t);
        a.register(t);
        let mut last = 0;
        assert!(!a.changed_since(t, &mut last), "the early bump was dropped");
        a.bump(other);
        assert!(!a.changed_since(t, &mut last));
        assert!(!a.changed_since(other, &mut last));
        a.bump(t);
        a.bump(t);
        assert!(a.changed_since(t, &mut last));
        assert!(!a.changed_since(t, &mut last), "seen once");
        a.forget(t);
        a.bump(t);
        assert!(!a.changed_since(t, &mut last));
    }
}
