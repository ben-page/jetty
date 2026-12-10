//! Damage routing from PTY reader threads to the session threads of the
//! clients showing a terminal, without a channel send per PTY read.
//!
//! The router owns visibility and publishes it here (write lock, rare). A
//! reader thread's [`TerminalSink::damaged`] takes the read lock, marks the
//! terminal dirty in the showing client's set and `try_send`s that client's
//! `bounded(1)` wake channel, which coalesces any number of marks into one
//! wake-up.
//!
//! A terminal may be streamed to several clients (its window, and any
//! connection previewing it), but its damage (`TermState::take_damage`) has
//! one consumer: the client whose window shows it, its *primary*. Every other
//! client's session sends all its rows and leaves the damage alone.
//!
//! Handing the damage over is race-free. The router switches the primary
//! here, before telling either session. A session asks
//! [`ClientDamage::is_primary`] while it holds the terminal's lock, and takes
//! the damage only then. A session that sees itself become primary sends one
//! full update first. So a session that lost the primary takes no damage
//! after the new primary's first full update: that update is taken under the
//! same lock, either after the old primary's last take (and so covers it) or
//! after the switch (when the old one no longer takes any). This holds in
//! whichever order the two windows learn about a tab moved between them.

use std::collections::HashMap;
use std::sync::Arc;

use crossbeam_channel::Sender;
use jetty_core::TerminalId;
use jetty_pty::TerminalSink;
use jetty_term::TermEvent;
use parking_lot::{Mutex, RwLock};

use crate::output_activity::OutputActivity;
use crate::router::RouterMsg;

mod pending_events;
pub(crate) use pending_events::PendingEvents;

/// One client's dirty terminals plus its wake channel, and the terminals
/// whose damage it consumes.
pub(crate) struct ClientDamage {
    dirty: Mutex<Vec<TerminalId>>,
    wake: Sender<()>,
    /// The terminals this client is the primary of (see the module doc).
    primary: Mutex<Vec<TerminalId>>,
}

impl ClientDamage {
    /// `wake` must be a `bounded(1)` sender.
    pub(crate) fn new(wake: Sender<()>) -> Self {
        Self {
            dirty: Mutex::new(Vec::new()),
            wake,
            primary: Mutex::new(Vec::new()),
        }
    }

    /// Whether this client consumes `t`'s damage. A session asks it while
    /// holding `t`'s lock (see the module doc).
    pub(crate) fn is_primary(&self, t: TerminalId) -> bool {
        self.primary.lock().contains(&t)
    }

    fn set_primary(&self, t: TerminalId, on: bool) {
        let mut p = self.primary.lock();
        let at = p.iter().position(|x| *x == t);
        match (on, at) {
            (true, None) => p.push(t),
            (false, Some(i)) => {
                p.swap_remove(i);
            }
            _ => {}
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

/// The clients streaming one terminal, and its primary among them.
#[derive(Default)]
struct Viewers {
    all: Vec<Arc<ClientDamage>>,
    primary: Option<Arc<ClientDamage>>,
}

/// Which clients show which terminal: the window whose workspace shows it
/// (its primary), and any connection whose Overview previews it.
#[derive(Default)]
pub(crate) struct DamageMap {
    shown_by: RwLock<HashMap<TerminalId, Viewers>>,
}

impl DamageMap {
    /// Marks `t` dirty for every client showing it.
    pub(crate) fn mark(&self, t: TerminalId) {
        if let Some(v) = self.shown_by.read().get(&t) {
            for c in &v.all {
                c.mark(t);
            }
        }
    }

    /// Replaces the terminals `client` shows: it stops showing `old` and
    /// shows `new`, and becomes the primary of each of `new` except
    /// `preview_only` (a terminal it only previews), taking over from any
    /// other primary. Other clients showing the same terminals are kept.
    pub(crate) fn set_shown(
        &self,
        client: &Arc<ClientDamage>,
        old: &[TerminalId],
        new: &[TerminalId],
        preview_only: Option<TerminalId>,
    ) {
        let mut map = self.shown_by.write();
        for t in old {
            if let Some(v) = map.get_mut(t) {
                v.all.retain(|c| !Arc::ptr_eq(c, client));
                if v.primary.as_ref().is_some_and(|p| Arc::ptr_eq(p, client)) {
                    v.primary = None;
                    client.set_primary(*t, false);
                }
                if v.all.is_empty() {
                    map.remove(t);
                }
            }
        }
        for t in new {
            let v = map.entry(*t).or_default();
            if !v.all.iter().any(|c| Arc::ptr_eq(c, client)) {
                v.all.push(Arc::clone(client));
            }
            if preview_only == Some(*t) {
                continue;
            }
            if let Some(prev) = v.primary.replace(Arc::clone(client))
                && !Arc::ptr_eq(&prev, client)
            {
                prev.set_primary(*t, false);
            }
            client.set_primary(*t, true);
        }
    }
}

/// The server's [`TerminalSink`]: damage goes through the [`DamageMap`],
/// output is counted in [`OutputActivity`] for the status poll, events merge
/// into the terminal's [`PendingEvents`] slot (the router is woken once per
/// empty-to-pending change), and exits go to the router.
pub(crate) struct ServerSink {
    damage: Arc<DamageMap>,
    activity: Arc<OutputActivity>,
    pending: Arc<PendingEvents>,
    router: Sender<RouterMsg>,
}

impl ServerSink {
    pub(crate) fn new(
        damage: Arc<DamageMap>,
        activity: Arc<OutputActivity>,
        pending: Arc<PendingEvents>,
        router: Sender<RouterMsg>,
    ) -> Self {
        Self {
            damage,
            activity,
            pending,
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
        if self.pending.merge(t, ev) {
            // Unbounded: never blocks the PTY reader. Fails only once the
            // router has ended, when nobody needs the events.
            let _ = self.router.send(RouterMsg::TermEvents(t));
        }
    }

    fn exited(&self, t: TerminalId, code: Option<i32>) {
        tracing::debug!(terminal = t.get(), ?code, "terminal exited");
        let _ = self.router.send(RouterMsg::TermExited(t, code));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::{bounded, unbounded};

    #[test]
    fn event_batches_coalesce_into_one_wake_per_terminal() {
        let (tx, rx) = unbounded();
        let sink = ServerSink::new(
            Arc::default(),
            Arc::default(),
            Arc::new(PendingEvents::default()),
            tx,
        );
        let (a, b) = (TerminalId::from(1), TerminalId::from(2));
        for i in 0..1000 {
            sink.events(a, vec![TermEvent::Bell, TermEvent::Title(format!("{i}"))]);
        }
        sink.events(b, vec![TermEvent::Bell]);
        let wakes: Vec<TerminalId> = rx
            .try_iter()
            .map(|m| match m {
                RouterMsg::TermEvents(t) => t,
                _ => panic!("only events wakes"),
            })
            .collect();
        assert_eq!(wakes, vec![a, b]);
    }

    #[test]
    fn marks_coalesce_into_one_wake_and_dedupe() {
        let (tx, rx) = bounded(1);
        let c = Arc::new(ClientDamage::new(tx));
        let map = DamageMap::default();
        let (a, b) = (TerminalId::from(1), TerminalId::from(2));
        map.set_shown(&c, &[], &[a, b], None);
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
        map.set_shown(&c1, &[], &[t], None);
        map.set_shown(&c2, &[], &[t], None);
        // c1 dropping t must not remove c2's entry.
        map.set_shown(&c1, &[t], &[], None);
        map.mark(t);
        assert!(rx1.is_empty());
        assert_eq!(rx2.len(), 1);
    }

    #[test]
    fn a_terminal_shown_by_two_clients_wakes_both() {
        let (tx1, rx1) = bounded(1);
        let (tx2, rx2) = bounded(1);
        let c1 = Arc::new(ClientDamage::new(tx1));
        let c2 = Arc::new(ClientDamage::new(tx2));
        let map = DamageMap::default();
        let t = TerminalId::from(5);
        // Its window, and a connection previewing it (twice: no duplicate).
        map.set_shown(&c1, &[], &[t], None);
        map.set_shown(&c2, &[], &[t], Some(t));
        map.set_shown(&c2, &[t], &[t], Some(t));
        map.mark(t);
        assert_eq!((rx1.len(), rx2.len()), (1, 1));
        let mut out = Vec::new();
        c2.take_into(&mut out);
        assert_eq!(out, vec![t]);
    }

    #[test]
    fn the_primary_moves_with_the_window_in_either_order() {
        let (tx1, _rx1) = bounded(1);
        let (tx2, _rx2) = bounded(1);
        let (tx3, _rx3) = bounded(1);
        let src = Arc::new(ClientDamage::new(tx1));
        let dst = Arc::new(ClientDamage::new(tx2));
        let previewer = Arc::new(ClientDamage::new(tx3));
        let map = DamageMap::default();
        let t = TerminalId::from(5);
        map.set_shown(&src, &[], &[t], None);
        map.set_shown(&previewer, &[], &[t], Some(t));
        assert!(src.is_primary(t) && !previewer.is_primary(t));

        // The destination learns first: it takes over at once, and the
        // source leaving does not take it back.
        map.set_shown(&dst, &[], &[t], None);
        assert!(dst.is_primary(t) && !src.is_primary(t));
        map.set_shown(&src, &[t], &[], None);
        assert!(dst.is_primary(t));

        // The source leaves first: no primary until the destination shows it.
        map.set_shown(&src, &[], &[t], None);
        assert!(src.is_primary(t) && !dst.is_primary(t));
        map.set_shown(&dst, &[t], &[], None);
        map.set_shown(&src, &[t], &[], None);
        assert!(!src.is_primary(t) && !dst.is_primary(t) && !previewer.is_primary(t));
        map.set_shown(&dst, &[], &[t], None);
        assert!(dst.is_primary(t));

        // A window that comes to only preview it gives it up.
        map.set_shown(&dst, &[t], &[t], Some(t));
        assert!(!dst.is_primary(t));
    }
}
