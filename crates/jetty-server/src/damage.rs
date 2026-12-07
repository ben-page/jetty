//! Damage routing from PTY reader threads to the session threads of the
//! clients showing a terminal, without a channel send per PTY read.
//!
//! The router owns visibility and publishes it here (write lock, rare). A
//! reader thread's [`TerminalSink::damaged`] takes the read lock, marks the
//! terminal dirty in the showing client's set and `try_send`s that client's
//! `bounded(1)` wake channel, which coalesces any number of marks into one
//! wake-up.

use std::collections::HashMap;
use std::sync::Arc;

use crossbeam_channel::Sender;
use jetty_core::TerminalId;
use jetty_pty::TerminalSink;
use jetty_term::TermEvent;
use parking_lot::{Mutex, RwLock};

use crate::output_activity::OutputActivity;
use crate::router::RouterMsg;

/// One client's dirty terminals plus its wake channel.
pub(crate) struct ClientDamage {
    dirty: Mutex<Vec<TerminalId>>,
    wake: Sender<()>,
}

impl ClientDamage {
    /// `wake` must be a `bounded(1)` sender.
    pub(crate) fn new(wake: Sender<()>) -> Self {
        Self {
            dirty: Mutex::new(Vec::new()),
            wake,
        }
    }

    /// Marks `t` dirty and wakes the session thread. Never blocks.
    pub(crate) fn mark(&self, t: TerminalId) {
        {
            let mut d = self.dirty.lock();
            if !d.contains(&t) {
                d.push(t);
            }
        }
        // Full means a wake-up is already pending; Disconnected means the
        // session has ended. Neither needs handling.
        let _ = self.wake.try_send(());
    }

    /// Moves the dirty terminals into `out` (no duplicates), leaving the set
    /// empty. Allocation-free once `out` has grown.
    pub(crate) fn take_into(&self, out: &mut Vec<TerminalId>) {
        let mut d = self.dirty.lock();
        for t in d.drain(..) {
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
}

/// Which client shows which terminal. A terminal is shown by at most one
/// client: a workspace is shown in at most one window (ADR-0006).
#[derive(Default)]
pub(crate) struct DamageMap {
    shown_by: RwLock<HashMap<TerminalId, Arc<ClientDamage>>>,
}

impl DamageMap {
    /// Marks `t` dirty for the client showing it, if any.
    pub(crate) fn mark(&self, t: TerminalId) {
        if let Some(c) = self.shown_by.read().get(&t) {
            c.mark(t);
        }
    }

    /// Replaces the terminals `client` shows: `old` entries are removed (if
    /// they still point at `client`), `new` entries are added.
    pub(crate) fn set_shown(
        &self,
        client: &Arc<ClientDamage>,
        old: &[TerminalId],
        new: &[TerminalId],
    ) {
        let mut map = self.shown_by.write();
        for t in old {
            if map.get(t).is_some_and(|c| Arc::ptr_eq(c, client)) {
                map.remove(t);
            }
        }
        for t in new {
            map.insert(*t, Arc::clone(client));
        }
    }
}

/// The server's [`TerminalSink`]: damage goes through the [`DamageMap`],
/// output is counted in [`OutputActivity`] for the status poll, events and
/// exits go to the router.
pub(crate) struct ServerSink {
    damage: Arc<DamageMap>,
    activity: Arc<OutputActivity>,
    router: Sender<RouterMsg>,
}

impl ServerSink {
    pub(crate) fn new(
        damage: Arc<DamageMap>,
        activity: Arc<OutputActivity>,
        router: Sender<RouterMsg>,
    ) -> Self {
        Self {
            damage,
            activity,
            router,
        }
    }
}

impl TerminalSink for ServerSink {
    /// Once per PTY batch: one relaxed increment for the status poll, then
    /// the damage mark.
    fn damaged(&self, t: TerminalId) {
        self.activity.bump(t);
        self.damage.mark(t);
    }

    fn events(&self, t: TerminalId, ev: Vec<TermEvent>) {
        // Unbounded: never blocks the PTY reader. Fails only once the router
        // has ended, when nobody needs the events.
        let _ = self.router.send(RouterMsg::TermEvents(t, ev));
    }

    fn exited(&self, t: TerminalId, code: Option<i32>) {
        tracing::debug!(terminal = t.get(), ?code, "terminal exited");
        let _ = self.router.send(RouterMsg::TermExited(t, code));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::bounded;

    #[test]
    fn marks_coalesce_into_one_wake_and_dedupe() {
        let (tx, rx) = bounded(1);
        let c = Arc::new(ClientDamage::new(tx));
        let map = DamageMap::default();
        let (a, b) = (TerminalId::from(1), TerminalId::from(2));
        map.set_shown(&c, &[], &[a, b]);
        for _ in 0..3 {
            map.mark(a);
        }
        map.mark(b);
        map.mark(TerminalId::from(9)); // not shown: ignored
        assert_eq!(rx.len(), 1);
        let mut out = Vec::new();
        c.take_into(&mut out);
        assert_eq!(out, vec![a, b]);
        c.take_into(&mut out);
        assert_eq!(out, vec![a, b], "nothing new");
    }

    #[test]
    fn set_shown_moves_terminals_between_clients() {
        let (tx1, rx1) = bounded(1);
        let (tx2, rx2) = bounded(1);
        let c1 = Arc::new(ClientDamage::new(tx1));
        let c2 = Arc::new(ClientDamage::new(tx2));
        let map = DamageMap::default();
        let t = TerminalId::from(5);
        map.set_shown(&c1, &[], &[t]);
        map.set_shown(&c2, &[], &[t]);
        // c1 dropping t must not remove c2's entry.
        map.set_shown(&c1, &[t], &[]);
        map.mark(t);
        assert!(rx1.is_empty());
        assert_eq!(rx2.len(), 1);
    }
}
