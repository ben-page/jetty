//! Each terminal's events not yet applied by the router: one bounded
//! pending slot per terminal, and one router wake per empty-to-pending
//! change (standards §3: a terminal that floods events must not grow the
//! router's inbox or delay every window).
//!
//! What a slot keeps, whatever arrives: one bell, the newest title (a
//! `ResetTitle` counts as a title), the newest folder, the newest 256 shell
//! marks, 64 status reports (the status engine's own record limit; a report
//! replaces only its own id, so they are kept in order, not newest-only),
//! 64 notifications, and 256 of any other kind. Of a kind over its cap the
//! newest survive, each where it arrived, so a single-value kind sits at its
//! newest place (`[Cwd a, mark, Cwd b]` leaves `[mark, Cwd b]`). When no
//! kind is over its cap nothing is dropped or reordered.
//!
//! No event is lost or applied twice. A merge and a take each hold the
//! slot's lock for their whole change, so a merge lands either before a take
//! (in what it took) or after it (into an empty slot, which wakes the router
//! again). A slot is empty exactly when no wake for it is outstanding: a
//! merge of a non-empty batch leaves the slot non-empty, and only a take
//! empties it. The lock is never held across a send or while events are
//! applied: a reader thread never waits for the router.

use std::collections::HashMap;
use std::mem;

use jetty_core::{MAX_RECORDS, TerminalId};
use jetty_term::TermEvent;
use parking_lot::Mutex;

/// How many kinds a slot caps separately.
const KINDS: usize = 7;

/// Each kind's cap, indexed by [`kind`].
const CAPS: [usize; KINDS] = [
    1,           // bell
    1,           // title
    1,           // folder
    256,         // shell marks
    MAX_RECORDS, // status reports
    64,          // notifications
    256,         // any other kind
];

/// The index of `ev`'s kind in [`CAPS`].
fn kind(ev: &TermEvent) -> usize {
    match ev {
        TermEvent::Bell => 0,
        TermEvent::Title(_) | TermEvent::ResetTitle => 1,
        TermEvent::Cwd(_) => 2,
        TermEvent::Shell(_) => 3,
        TermEvent::ProgramStatus(_) => 4,
        TermEvent::Notification(_) => 5,
        // `PtyWrite` (never delivered to the sink) and kinds newer than
        // this match: kept in order under their own cap.
        _ => 6,
    }
}

/// Removes the first (oldest) `skip[k]` events of each kind `k` from
/// `events`, keeping the order of the rest. Returns how many it removed.
fn drop_oldest(events: &mut Vec<TermEvent>, mut skip: [usize; KINDS]) -> usize {
    let total: usize = skip.iter().sum();
    if total > 0 {
        events.retain(|ev| {
            let left = &mut skip[kind(ev)];
            let keep = *left == 0;
            *left = left.saturating_sub(1);
            keep
        });
    }
    total
}

/// One terminal's events not yet taken.
#[derive(Default)]
struct Slot {
    /// In arrival order; each kind within its cap.
    events: Vec<TermEvent>,
    /// How many of `events` are of each kind.
    counts: [usize; KINDS],
    /// Events dropped over a cap since the last take.
    dropped: usize,
}

/// Every terminal's pending slot, shared by the sink (which merges) and the
/// router (which takes). See the module doc.
#[derive(Default)]
pub(crate) struct PendingEvents {
    slots: Mutex<HashMap<TerminalId, Slot>>,
}

impl PendingEvents {
    /// Merges a batch of terminal `t`'s events into its slot. Returns
    /// whether the slot went from empty to pending: the caller then sends
    /// the router one wake for `t`.
    pub(crate) fn merge(&self, t: TerminalId, mut ev: Vec<TermEvent>) -> bool {
        if ev.is_empty() {
            return false;
        }
        // Outside the lock, the batch is cut to each kind's cap on its own,
        // so the merge below is bounded however large the batch is.
        let mut counts = [0_usize; KINDS];
        for e in &ev {
            counts[kind(e)] += 1;
        }
        let mut over = [0_usize; KINDS];
        for k in 0..KINDS {
            over[k] = counts[k].saturating_sub(CAPS[k]);
            counts[k] -= over[k];
        }
        let mut dropped = drop_oldest(&mut ev, over);

        let mut slots = self.slots.lock();
        let slot = slots.entry(t).or_default();
        let was_empty = slot.events.is_empty();
        // What the slot holds is older than the batch: it gives way first.
        for k in 0..KINDS {
            over[k] = (slot.counts[k] + counts[k]).saturating_sub(CAPS[k]);
            slot.counts[k] += counts[k] - over[k];
        }
        dropped += drop_oldest(&mut slot.events, over);
        slot.events.append(&mut ev);
        slot.dropped += dropped;
        was_empty
    }

    /// Takes terminal `t`'s pending events into `out` (cleared first), in
    /// arrival order, leaving its slot empty with `out`'s old capacity.
    /// Returns how many were dropped over a cap since the last take, which
    /// is logged once here.
    pub(crate) fn take(&self, t: TerminalId, out: &mut Vec<TermEvent>) -> usize {
        out.clear();
        let dropped = {
            let mut slots = self.slots.lock();
            let Some(slot) = slots.get_mut(&t) else {
                return 0;
            };
            mem::swap(&mut slot.events, out);
            slot.counts = [0; KINDS];
            mem::take(&mut slot.dropped)
        };
        if dropped > 0 {
            tracing::debug!(
                terminal = t.get(),
                dropped,
                kept = out.len(),
                "a terminal's events were coalesced"
            );
        }
        dropped
    }

    /// Removes terminal `t`'s slot: it has exited.
    pub(crate) fn remove(&self, t: TerminalId) {
        self.slots.lock().remove(&t);
    }

    /// Whether terminal `t` has a slot.
    #[cfg(test)]
    pub(crate) fn holds(&self, t: TerminalId) -> bool {
        self.slots.lock().contains_key(&t)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    use crossbeam_channel::unbounded;
    use jetty_core::{
        MarkKind, NotifySource, ReportState, ShellMark, StatusReport, TerminalId,
        TerminalNotification,
    };
    use jetty_term::TermEvent;

    use super::*;

    fn mark(i: i32) -> TermEvent {
        TermEvent::Shell(ShellMark {
            kind: MarkKind::CommandEnd { exit: Some(i) },
            nonce: None,
        })
    }

    fn note(i: usize) -> TermEvent {
        let n = TerminalNotification::new(NotifySource::Osc9, None, &format!("n{i}"), None, None);
        TermEvent::Notification(n.unwrap_or_else(|| panic!("notification {i}")))
    }

    fn report(i: usize) -> TermEvent {
        TermEvent::ProgramStatus(StatusReport {
            state: ReportState::Working,
            id: Some(format!("r{i}")),
            kind: None,
            progress: None,
            app: None,
            title: None,
            msg: None,
        })
    }

    fn cwd(s: &str) -> TermEvent {
        TermEvent::Cwd(s.to_owned())
    }

    fn taken(p: &PendingEvents, t: TerminalId) -> (Vec<TermEvent>, usize) {
        let mut out = Vec::new();
        let dropped = p.take(t, &mut out);
        (out, dropped)
    }

    #[test]
    fn a_flood_keeps_one_bell_and_the_newest_of_each() {
        let p = PendingEvents::default();
        let t = TerminalId::from(1);
        let mut first = vec![TermEvent::Title("a".to_owned()), cwd("x")];
        first.extend(std::iter::repeat_n(TermEvent::Bell, 100_000));
        first.extend((0..150).map(mark));
        first.extend((0..40).map(report));
        let mut second = vec![TermEvent::Title("b".to_owned())];
        second.extend((0..70).map(note));
        second.push(cwd("y"));
        second.extend((150..300).map(mark));
        second.extend((40..70).map(report));
        second.extend([TermEvent::ResetTitle, cwd("z")]);

        assert!(p.merge(t, first), "the first batch wakes the router");
        assert!(!p.merge(t, second), "the second joins the pending slot");
        let (got, dropped) = taken(&p, t);

        // One bell, at the newest bell's place; the newest 256 marks, 64
        // reports and 64 notifications; the title ends reset; the newest
        // folder. Everything keeps its arrival order.
        let mut want = vec![TermEvent::Bell];
        want.extend((44..150).map(mark));
        want.extend((6..40).map(report));
        want.extend((0..70).skip(6).map(note));
        want.extend((150..300).map(mark));
        want.extend((40..70).map(report));
        want.extend([TermEvent::ResetTitle, cwd("z")]);
        assert_eq!(got.len(), want.len());
        assert_eq!(got, want);
        // 99,999 bells, 2 titles, 2 folders, 44 marks, 6 reports, 6
        // notifications.
        assert_eq!(dropped, 99_999 + 2 + 2 + 44 + 6 + 6);

        // A single-value kind that repeats survives at its newest place,
        // within a batch and across batches.
        assert!(p.merge(t, vec![cwd("a"), mark(1), cwd("b")]));
        assert_eq!(taken(&p, t), (vec![mark(1), cwd("b")], 1));
        assert!(p.merge(t, vec![cwd("a")]));
        assert!(!p.merge(t, vec![mark(1), cwd("b")]));
        assert_eq!(taken(&p, t), (vec![mark(1), cwd("b")], 1));
    }

    #[test]
    fn nothing_is_reordered_when_no_kind_repeats() {
        let p = PendingEvents::default();
        let t = TerminalId::from(1);
        let first = vec![note(0), mark(0), cwd("x")];
        let second = vec![
            TermEvent::PtyWrite(b"r".to_vec()),
            report(0),
            TermEvent::Bell,
            TermEvent::Title("t".to_owned()),
        ];
        let mut want = first.clone();
        want.extend(second.clone());
        assert!(p.merge(t, first));
        assert!(!p.merge(t, second));
        assert_eq!(taken(&p, t), (want, 0));
        assert_eq!(taken(&p, t), (Vec::new(), 0), "taken once");
    }

    #[test]
    fn events_merged_during_a_take_are_applied_once() {
        const N: i32 = 20_000;
        let p = Arc::new(PendingEvents::default());
        let t = TerminalId::from(1);
        let (tx, rx) = unbounded();
        let reader = {
            let p = Arc::clone(&p);
            thread::spawn(move || {
                for i in 0..N {
                    if p.merge(t, vec![mark(i)]) {
                        tx.send(()).unwrap_or_else(|e| panic!("send: {e}"));
                    }
                }
            })
        };
        let exit = |ev: TermEvent| match ev {
            TermEvent::Shell(ShellMark {
                kind: MarkKind::CommandEnd { exit: Some(i) },
                ..
            }) => i,
            other => panic!("not a mark: {other:?}"),
        };
        let (mut seen, mut dropped, mut out) = (Vec::new(), 0, Vec::new());
        while seen.len() + dropped < N as usize {
            // A liveness bound, not a timing assertion: a lost wake would
            // leave events pending with nobody told.
            rx.recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|e| panic!("a wake for every empty-to-pending change: {e}"));
            dropped += p.take(t, &mut out);
            assert!(!out.is_empty(), "every wake finds events");
            seen.extend(out.drain(..).map(exit));
        }
        reader.join().unwrap_or_else(|_| panic!("reader panicked"));
        assert_eq!(seen.len() + dropped, N as usize);
        assert!(
            seen.windows(2).all(|w| w[0] < w[1]),
            "each event once, in order"
        );
        assert!(rx.try_recv().is_err(), "no wake left over");
        assert_eq!(taken(&p, t), (Vec::new(), 0));
    }

    #[test]
    fn a_removed_slot_holds_nothing() {
        let p = PendingEvents::default();
        let t = TerminalId::from(1);
        assert!(p.merge(t, vec![TermEvent::Bell]));
        p.remove(t);
        assert!(!p.holds(t));
        assert_eq!(taken(&p, t), (Vec::new(), 0));
    }
}
