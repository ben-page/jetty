//! Each terminal's events not yet applied by the router: one bounded
//! pending slot per terminal, and one router wake per empty-to-pending
//! change (standards §3: a terminal that floods events must not grow the
//! router's inbox or delay every window).
//!
//! What a slot keeps, whatever arrives: one bell, the newest title (a
//! `ResetTitle` counts as a title), the newest folder, the newest 256 shell
//! marks, 64 notifications, 256 of any other kind, and status reports
//! coalesced by id. Of a kind over its cap the newest survive, each where it
//! arrived, so a single-value kind sits at its newest place (`[Cwd a, mark,
//! Cwd b]` leaves `[mark, Cwd b]`). When no kind repeats and none is over its
//! cap, nothing is dropped or reordered.
//!
//! Status reports follow the status engine, which keeps one record per id
//! (at most `MAX_RECORDS`, 64) and replaces a record wholesale with a newer
//! report for its id. So a report supersedes an older pending report with
//! the same id and the same clear-or-not, and takes its own arrival place. A
//! clear is never superseded by a later report for its id: it removes the
//! id's whole subtree. A repeated clear supersedes the older one. The
//! newest 64 such distinct reports are kept, which is what applying every
//! report would leave, up to the engine's own limit of 64 records.
//!
//! What a slot drops is counted in two kinds. Coalescing is normal: a
//! replaced title, folder or bell, or a superseded report loses nothing the
//! router would have kept. Overflow is real loss: marks, reports,
//! notifications or other events over their cap. A take returns both
//! counts, and logs overflow at `warn`, at most once per terminal per
//! [`WARN_EVERY`] (see [`Slot::warn_due`]); coalescing is only traced.
//!
//! No event is lost or applied twice. A merge and a take each hold the
//! slot's lock for their whole change, so a merge lands either before a take
//! (in what it took) or after it (into an empty slot, which wakes the router
//! again). A slot is empty exactly when no wake for it is outstanding: a
//! merge of a non-empty batch leaves the slot non-empty, and only a take
//! empties it. The lock is never held across a send, a log call or while
//! events are applied: a reader thread never waits for the router.

use std::collections::HashMap;
use std::mem;
use std::time::{Duration, Instant};

use jetty_core::{MAX_RECORDS, StatusReport, TerminalId};
use jetty_term::TermEvent;
use parking_lot::Mutex;

/// The least time between two overflow warnings for one terminal. A flooding
/// terminal is taken thousands of times a second; a warning per take would
/// make the log the flood. Per terminal, so one flood never silences
/// another's warning.
const WARN_EVERY: Duration = Duration::from_secs(10);

/// A kind of event a slot caps separately. The discriminant indexes the
/// per-kind count arrays; [`Kind::ALL`] lists the kinds in that order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Kind {
    Bell,
    Title,
    Folder,
    Mark,
    Report,
    Notification,
    Other,
}

impl Kind {
    /// Every kind, in discriminant order (a test checks it).
    const ALL: [Kind; 7] = [
        Kind::Bell,
        Kind::Title,
        Kind::Folder,
        Kind::Mark,
        Kind::Report,
        Kind::Notification,
        Kind::Other,
    ];

    /// How many kinds there are.
    const COUNT: usize = Self::ALL.len();

    /// The kind of `ev`.
    fn of(ev: &TermEvent) -> Self {
        match ev {
            TermEvent::Bell => Kind::Bell,
            TermEvent::Title(_) | TermEvent::ResetTitle => Kind::Title,
            TermEvent::Cwd { .. } => Kind::Folder,
            TermEvent::Shell(_) => Kind::Mark,
            TermEvent::ProgramStatus(_) => Kind::Report,
            TermEvent::Notification(_) => Kind::Notification,
            // Kinds newer than this match (`TermEvent` is non-exhaustive):
            // kept in order under their own cap.
            _ => Kind::Other,
        }
    }

    /// The most events of this kind a slot keeps. Status reports count
    /// distinct reports (see the module doc).
    const fn cap(self) -> usize {
        match self {
            Kind::Bell | Kind::Title | Kind::Folder => 1,
            Kind::Mark | Kind::Other => 256,
            Kind::Report => MAX_RECORDS,
            Kind::Notification => 64,
        }
    }

    /// Whether dropping an event of this kind over its cap is real loss.
    /// The newest bell, title and folder replace the older ones: nothing is
    /// lost. A report is lost when the slot or a batch evicts a distinct
    /// report over the cap, so this counts it as overflow; a superseded
    /// report is coalesced, and `merge` counts it apart.
    const fn overflows(self) -> bool {
        !matches!(self, Kind::Bell | Kind::Title | Kind::Folder)
    }
}

/// What a slot dropped, in the two kinds the module doc names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Drops {
    /// Events a newer one replaced.
    pub(crate) coalesced: usize,
    /// Events lost over a cap.
    pub(crate) overflowed: usize,
}

impl Drops {
    /// Counts what `cut` removed over the caps, by kind.
    fn add_skipped(&mut self, skipped: [usize; Kind::COUNT]) {
        for k in Kind::ALL {
            let n = skipped[k as usize];
            if k.overflows() {
                self.overflowed += n;
            } else {
                self.coalesced += n;
            }
        }
    }

    fn add(&mut self, other: Drops) {
        self.coalesced += other.coalesced;
        self.overflowed += other.overflowed;
    }
}

/// The reports of `events` that no later report there supersedes: the
/// newest [`MAX_RECORDS`] of them.
struct Surviving {
    /// Their indices in `events`.
    kept: Vec<usize>,
    /// Distinct reports lost over the cap (each with its repeats, which are
    /// coalesced into it): the oldest ones.
    capped: usize,
}

/// Which of `events`' reports survive. Allocates only for a batch with
/// reports; `kept` and the capped reports it also compares against are
/// distinct reports, so the walk is bounded by the batch's distinct reports
/// (jetty-term's `EventBatch` keeps at most `MAX_RECORDS` of them).
fn surviving_reports(events: &[TermEvent]) -> Surviving {
    let mut kept: Vec<usize> = Vec::new();
    let mut lost: Vec<usize> = Vec::new();
    let superseded_in = |seen: &[usize], r: &StatusReport| {
        seen.iter()
            .any(|&j| matches!(&events[j], TermEvent::ProgramStatus(n) if n.supersedes(r)))
    };
    for (i, e) in events.iter().enumerate().rev() {
        let TermEvent::ProgramStatus(r) = e else {
            continue;
        };
        if superseded_in(&kept, r) || superseded_in(&lost, r) {
            continue;
        }
        if kept.len() < Kind::Report.cap() {
            kept.push(i);
        } else {
            lost.push(i);
        }
    }
    Surviving {
        kept,
        capped: lost.len(),
    }
}

/// Removes from `events` the reports `gone` names (by index and report),
/// then the first (oldest) `skip[k]` remaining events of each kind `k`,
/// keeping the order of the rest. Returns how many `gone` removed, and how
/// many the skips removed of each kind.
fn cut(
    events: &mut Vec<TermEvent>,
    mut skip: [usize; Kind::COUNT],
    mut gone: impl FnMut(usize, &StatusReport) -> bool,
) -> (usize, [usize; Kind::COUNT]) {
    let mut removed = 0;
    let mut skipped = [0; Kind::COUNT];
    let mut at = 0;
    events.retain(|ev| {
        let i = at;
        at += 1;
        if let TermEvent::ProgramStatus(r) = ev
            && gone(i, r)
        {
            removed += 1;
            return false;
        }
        let k = Kind::of(ev) as usize;
        let keep = skip[k] == 0;
        if !keep {
            skip[k] -= 1;
            skipped[k] += 1;
        }
        keep
    });
    (removed, skipped)
}

/// One terminal's events not yet taken.
#[derive(Default)]
struct Slot {
    /// In arrival order; each kind within its cap.
    events: Vec<TermEvent>,
    /// How many of `events` are of each kind.
    counts: [usize; Kind::COUNT],
    /// What was dropped since the last take.
    dropped: Drops,
    /// Overflow not yet in a warning.
    unreported: usize,
    /// When this terminal's last overflow warning was due.
    last_warn: Option<Instant>,
}

impl Slot {
    /// Adds `overflowed` to the overflow no warning has reported yet and
    /// returns it, with a restart of the rate limit, if a warning is due at
    /// `now`: the first one for the terminal, or one [`WARN_EVERY`] after
    /// the last. Allocation-free, and what a take does under the lock; the
    /// log call itself is outside it.
    fn warn_due(&mut self, overflowed: usize, now: Instant) -> Option<usize> {
        self.unreported += overflowed;
        if self.unreported == 0
            || self
                .last_warn
                .is_some_and(|at| now.saturating_duration_since(at) < WARN_EVERY)
        {
            return None;
        }
        self.last_warn = Some(now);
        Some(mem::take(&mut self.unreported))
    }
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
        // Outside the lock, the batch is cut to each kind's cap on its own
        // (reports: coalesced by id), so the merge below is bounded however
        // large the batch is.
        let mut counts = [0_usize; Kind::COUNT];
        for e in &ev {
            counts[Kind::of(e) as usize] += 1;
        }
        let mut over = [0_usize; Kind::COUNT];
        for k in Kind::ALL {
            if k != Kind::Report {
                let i = k as usize;
                over[i] = counts[i].saturating_sub(k.cap());
                counts[i] -= over[i];
            }
        }
        let surviving = if counts[Kind::Report as usize] > 0 {
            surviving_reports(&ev)
        } else {
            Surviving {
                kept: Vec::new(),
                capped: 0,
            }
        };
        counts[Kind::Report as usize] = surviving.kept.len();
        let (gone, skipped) = cut(&mut ev, over, |i, _| !surviving.kept.contains(&i));
        let mut dropped = Drops::default();
        dropped.add_skipped(skipped);
        dropped.overflowed += surviving.capped;
        dropped.coalesced += gone - surviving.capped;
        // The batch's reports, once, for the slot's reports to be compared
        // with (at most `MAX_RECORDS`).
        let batch_reports: Vec<&StatusReport> = if counts[Kind::Report as usize] > 0 {
            ev.iter()
                .filter_map(|e| match e {
                    TermEvent::ProgramStatus(r) => Some(r),
                    _ => None,
                })
                .collect()
        } else {
            Vec::new()
        };

        let mut slots = self.slots.lock();
        let slot = slots.entry(t).or_default();
        let was_empty = slot.events.is_empty();
        // What the slot holds is older than the batch: it gives way first.
        // A pending report the batch supersedes goes (one scan); then the
        // oldest of each kind over its cap.
        let (superseded, _) = cut(&mut slot.events, [0; Kind::COUNT], |_, r| {
            batch_reports.iter().any(|n| n.supersedes(r))
        });
        slot.counts[Kind::Report as usize] -= superseded;
        dropped.coalesced += superseded;
        for k in Kind::ALL {
            let i = k as usize;
            over[i] = (slot.counts[i] + counts[i]).saturating_sub(k.cap());
            slot.counts[i] += counts[i] - over[i];
        }
        let (_, skipped) = cut(&mut slot.events, over, |_, _| false);
        dropped.add_skipped(skipped);
        drop(batch_reports);
        slot.events.append(&mut ev);
        slot.dropped.add(dropped);
        was_empty
    }

    /// Takes terminal `t`'s pending events into `out` (cleared first), in
    /// arrival order, leaving its slot empty with `out`'s old capacity.
    /// Returns what was dropped since the last take. Overflow is logged
    /// here, outside the lock, at most once per terminal per [`WARN_EVERY`].
    pub(crate) fn take(&self, t: TerminalId, out: &mut Vec<TermEvent>) -> Drops {
        let (dropped, warn) = self.take_at(t, out, Instant::now());
        if let Some(overflowed) = warn {
            tracing::warn!(
                terminal = t.get(),
                overflowed,
                kept = out.len(),
                "a terminal's events overflowed their caps and were dropped"
            );
        }
        if dropped.coalesced > 0 {
            tracing::trace!(
                terminal = t.get(),
                coalesced = dropped.coalesced,
                "a terminal's events were coalesced"
            );
        }
        dropped
    }

    /// [`take`](Self::take) at time `now`, returning the overflow a warning
    /// is due for instead of logging it.
    fn take_at(
        &self,
        t: TerminalId,
        out: &mut Vec<TermEvent>,
        now: Instant,
    ) -> (Drops, Option<usize>) {
        out.clear();
        let mut slots = self.slots.lock();
        let Some(slot) = slots.get_mut(&t) else {
            return (Drops::default(), None);
        };
        mem::swap(&mut slot.events, out);
        slot.counts = [0; Kind::COUNT];
        let dropped = mem::take(&mut slot.dropped);
        let warn = slot.warn_due(dropped.overflowed, now);
        (dropped, warn)
    }

    /// Removes terminal `t`'s slot: it has exited. The slot's events are
    /// dropped after the lock is released.
    pub(crate) fn remove(&self, t: TerminalId) {
        if let Some(overflowed) = self.remove_slot(t) {
            tracing::warn!(
                terminal = t.get(),
                overflowed,
                "a terminal's events overflowed their caps and were dropped"
            );
        }
    }

    /// [`remove`](Self::remove), returning the overflow a warning is due for
    /// instead of logging it: what no warning reported yet, plus what was
    /// merged but not yet taken.
    fn remove_slot(&self, t: TerminalId) -> Option<usize> {
        let slot = self.slots.lock().remove(&t)?;
        let overflowed = slot.unreported + slot.dropped.overflowed;
        drop(slot);
        (overflowed > 0).then_some(overflowed)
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
            app: None,
            title: None,
            msg: None,
        })
    }

    /// A report for `id` in `state`, told apart by `n` (its message).
    fn rep(id: Option<&str>, state: ReportState, n: u8) -> TermEvent {
        TermEvent::ProgramStatus(StatusReport {
            state,
            id: id.map(str::to_owned),
            app: None,
            title: None,
            msg: Some(n.to_string()),
        })
    }

    fn cwd(s: &str) -> TermEvent {
        TermEvent::Cwd {
            host: String::new(),
            path: s.to_owned(),
        }
    }

    fn taken(p: &PendingEvents, t: TerminalId) -> (Vec<TermEvent>, Drops) {
        let mut out = Vec::new();
        let dropped = p.take(t, &mut out);
        (out, dropped)
    }

    /// What a take dropped: `coalesced` replaced, `overflowed` lost.
    /// Merges `n` marks over the mark cap.
    fn flood(p: &PendingEvents, t: TerminalId, n: i32) {
        p.merge(t, (0..256 + n).map(mark).collect());
    }

    fn drops(coalesced: usize, overflowed: usize) -> Drops {
        Drops {
            coalesced,
            overflowed,
        }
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
        // Coalesced: 99,999 bells, 2 titles, 2 folders. Overflowed: 44 marks,
        // 6 reports, 6 notifications.
        assert_eq!(dropped, drops(99_999 + 2 + 2, 44 + 6 + 6));

        // A single-value kind that repeats survives at its newest place,
        // within a batch and across batches.
        assert!(p.merge(t, vec![cwd("a"), mark(1), cwd("b")]));
        assert_eq!(taken(&p, t), (vec![mark(1), cwd("b")], drops(1, 0)));
        assert!(p.merge(t, vec![cwd("a")]));
        assert!(!p.merge(t, vec![mark(1), cwd("b")]));
        assert_eq!(taken(&p, t), (vec![mark(1), cwd("b")], drops(1, 0)));
    }

    /// The status engine keeps a record per id, and a newer report replaces
    /// only its own id's record: a flood on one id must not evict another's.
    #[test]
    fn a_report_flood_on_one_id_keeps_the_other_ids() {
        use ReportState::{Clear, Working};
        let p = PendingEvents::default();
        let t = TerminalId::from(1);
        let mut flood = vec![rep(Some("a"), Working, 0)];
        flood.extend((0..100).map(|i| rep(Some("b"), Working, i)));
        assert!(p.merge(t, flood));
        assert_eq!(
            taken(&p, t),
            (
                vec![rep(Some("a"), Working, 0), rep(Some("b"), Working, 99)],
                drops(99, 0)
            )
        );

        // The same across batches, and for reports with no id.
        assert!(p.merge(t, vec![rep(None, Working, 1), rep(Some("a"), Working, 0)]));
        for i in 2..100 {
            assert!(!p.merge(t, vec![rep(None, Working, i)]));
        }
        assert_eq!(
            taken(&p, t),
            (
                vec![rep(Some("a"), Working, 0), rep(None, Working, 99)],
                drops(98, 0)
            )
        );

        // A clear is never superseded by a later report for its id: it
        // removes a whole subtree. A repeated clear is.
        assert!(p.merge(
            t,
            vec![
                rep(Some("x"), Working, 0),
                rep(Some("x"), Clear, 0),
                rep(Some("x"), Working, 1),
            ]
        ));
        assert!(!p.merge(
            t,
            vec![rep(Some("x"), Clear, 1), rep(Some("x"), Working, 2)]
        ));
        assert_eq!(
            taken(&p, t),
            (
                vec![rep(Some("x"), Clear, 1), rep(Some("x"), Working, 2)],
                drops(3, 0)
            )
        );
    }

    #[test]
    fn every_kind_indexes_its_own_slot() {
        for (i, k) in Kind::ALL.into_iter().enumerate() {
            assert_eq!(k as usize, i, "{k:?} sits at its discriminant");
        }
        assert_eq!(Kind::COUNT, Kind::ALL.len());
        let evs = [
            (TermEvent::Bell, Kind::Bell),
            (TermEvent::Title(String::new()), Kind::Title),
            (TermEvent::ResetTitle, Kind::Title),
            (cwd("x"), Kind::Folder),
            (mark(0), Kind::Mark),
            (report(0), Kind::Report),
            (note(0), Kind::Notification),
        ];
        for (ev, k) in &evs {
            assert_eq!(Kind::of(ev), *k, "{ev:?}");
        }
    }

    /// A replaced title, folder or bell is normal; marks, reports and
    /// notifications over their caps are real loss, counted apart.
    #[test]
    fn overflow_is_counted_apart_from_coalescing() {
        let p = PendingEvents::default();
        let t = TerminalId::from(1);
        // 2 bells and 2 titles and 2 folders coalesce; 300 marks overflow
        // by 44.
        let mut batch = vec![TermEvent::Bell, TermEvent::Bell, cwd("a"), cwd("b")];
        batch.extend([TermEvent::Title("a".into()), TermEvent::Title("b".into())]);
        batch.extend((0..300).map(mark));
        assert!(p.merge(t, batch));
        assert_eq!(taken(&p, t).1, drops(3, 44));

        // 70 distinct reports: 6 overflow. Repeating one id's report
        // coalesces.
        let mut batch: Vec<TermEvent> = (0..70).map(report).collect();
        batch.extend([report(69), report(69)]);
        assert!(p.merge(t, batch));
        assert_eq!(taken(&p, t).1, drops(2, 6));

        // Across batches: 64 pending reports, then 10 new ones, one a
        // repeat.
        assert!(p.merge(t, (0..64).map(report).collect()));
        assert!(!p.merge(t, (60..70).map(report).collect()));
        assert_eq!(taken(&p, t).1, drops(4, 6));

        // 70 notifications: 6 overflow.
        assert!(p.merge(t, (0..70).map(note).collect()));
        assert_eq!(taken(&p, t).1, drops(0, 6));
    }

    #[test]
    fn overflow_warns_once_per_interval_per_terminal() {
        let p = PendingEvents::default();
        let (a, b) = (TerminalId::from(1), TerminalId::from(2));
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut out = Vec::new();

        // Coalescing alone never warns.
        p.merge(a, vec![TermEvent::Bell, TermEvent::Bell]);
        assert_eq!(p.take_at(a, &mut out, at(0)), (drops(1, 0), None));
        // The first overflow warns at once, with its count.
        flood(&p, a, 5);
        assert_eq!(p.take_at(a, &mut out, at(1)), (drops(0, 5), Some(5)));
        // Within the interval it stays quiet, but is not forgotten.
        flood(&p, a, 3);
        assert_eq!(p.take_at(a, &mut out, at(2)), (drops(0, 3), None));
        flood(&p, a, 4);
        assert_eq!(p.take_at(a, &mut out, at(10)), (drops(0, 4), None));
        // A take with no overflow after the interval has nothing to report
        // until some arrives; then the warning carries the quiet counts.
        assert_eq!(p.take_at(a, &mut out, at(30)), (Drops::default(), Some(7)));
        assert_eq!(p.take_at(a, &mut out, at(31)), (Drops::default(), None));
        // The interval's exact end: 10 s after the last warning (at 30 s)
        // warns, 1 ns short of it does not.
        flood(&p, a, 1);
        let short = at(30) + Duration::from_nanos(9_999_999_999);
        assert_eq!(p.take_at(a, &mut out, short), (drops(0, 1), None));
        flood(&p, a, 1);
        assert_eq!(
            p.take_at(a, &mut out, at(30) + WARN_EVERY),
            (drops(0, 1), Some(2))
        );
        // Another terminal has its own limit.
        flood(&p, b, 2);
        assert_eq!(p.take_at(b, &mut out, at(3)), (drops(0, 2), Some(2)));
    }

    /// The newest bell's place wins across batches, as within one.
    #[test]
    fn a_bell_across_batches_sits_at_its_newest_place() {
        let p = PendingEvents::default();
        let t = TerminalId::from(1);
        assert!(p.merge(t, vec![TermEvent::Bell, mark(1)]));
        assert!(!p.merge(t, vec![TermEvent::Bell]));
        assert_eq!(taken(&p, t), (vec![mark(1), TermEvent::Bell], drops(1, 0)));
    }

    /// A clear removes the id's subtree, so it never lets a report for a
    /// parent or a child go that the engine would have applied.
    #[test]
    fn a_parent_clear_keeps_the_reports_around_it() {
        use ReportState::{Clear, Working};
        let p = PendingEvents::default();
        let t = TerminalId::from(1);
        let (parent, child) = (Some("p"), Some("p/c"));

        // The child's report after the clear supersedes the one before it
        // (same id); the parent's clear between them stays.
        assert!(p.merge(
            t,
            vec![
                rep(child, Working, 1),
                rep(parent, Clear, 2),
                rep(child, Working, 3),
            ]
        ));
        assert_eq!(
            taken(&p, t),
            (
                vec![rep(parent, Clear, 2), rep(child, Working, 3)],
                drops(1, 0)
            )
        );

        // Across batches: the child's later report supersedes its earlier
        // one (the engine replaces a record by id), but the parent's clear
        // supersedes nothing of the child's and is superseded by no child's
        // report.
        assert!(p.merge(t, vec![rep(child, Working, 1), rep(parent, Working, 2)]));
        assert!(!p.merge(t, vec![rep(parent, Clear, 3)]));
        assert!(!p.merge(t, vec![rep(child, Clear, 4), rep(child, Working, 5)]));
        assert_eq!(
            taken(&p, t),
            (
                vec![
                    rep(parent, Working, 2),
                    rep(parent, Clear, 3),
                    rep(child, Clear, 4),
                    rep(child, Working, 5),
                ],
                drops(1, 0)
            )
        );

        // A report for the parent itself after its clear is kept after it.
        assert!(p.merge(t, vec![rep(parent, Clear, 1), rep(parent, Working, 2)]));
        assert!(!p.merge(t, vec![rep(parent, Clear, 3)]));
        assert_eq!(
            taken(&p, t),
            (
                vec![rep(parent, Working, 2), rep(parent, Clear, 3)],
                drops(1, 0)
            )
        );
    }

    /// Repeats of a report coalesce; only a distinct report over the cap is
    /// lost.
    #[test]
    fn repeated_reports_over_the_cap_are_not_overflow() {
        let p = PendingEvents::default();
        let t = TerminalId::from(1);
        let rounds = |ids: usize| -> Vec<TermEvent> {
            (0..100)
                .flat_map(|n| {
                    (0..ids).map(move |i| rep(Some(&format!("id{i}")), ReportState::Working, n))
                })
                .collect()
        };
        // 64 ids, 100 reports each: every older report repeats a kept id.
        assert!(p.merge(t, rounds(64)));
        let (got, d) = taken(&p, t);
        assert_eq!((got.len(), d), (64, drops(64 * 99, 0)));
        // 65 ids: the oldest distinct id is lost, with its repeats.
        assert!(p.merge(t, rounds(65)));
        let (got, d) = taken(&p, t);
        assert_eq!((got.len(), d), (64, drops(64 * 99 + 99, 1)));
        assert!(!got.contains(&rep(Some("id0"), ReportState::Working, 99)));
    }

    #[test]
    fn nothing_is_reordered_when_no_kind_repeats() {
        let p = PendingEvents::default();
        let t = TerminalId::from(1);
        let first = vec![note(0), mark(0), cwd("x")];
        let second = vec![report(0), TermEvent::Bell, TermEvent::Title("t".to_owned())];
        let mut want = first.clone();
        want.extend(second.clone());
        assert!(p.merge(t, first));
        assert!(!p.merge(t, second));
        assert_eq!(taken(&p, t), (want, Drops::default()));
        assert_eq!(taken(&p, t), (Vec::new(), Drops::default()), "taken once");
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
            let d = p.take(t, &mut out);
            dropped += d.coalesced + d.overflowed;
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
        assert_eq!(taken(&p, t), (Vec::new(), Drops::default()));
    }

    #[test]
    fn a_removed_slot_holds_nothing() {
        let p = PendingEvents::default();
        let t = TerminalId::from(1);
        assert!(p.merge(t, vec![TermEvent::Bell]));
        p.remove(t);
        assert!(!p.holds(t));
        assert_eq!(taken(&p, t), (Vec::new(), Drops::default()));
    }

    #[test]
    fn a_removed_slot_reports_overflow_not_yet_taken_or_warned() {
        let p = PendingEvents::default();
        let (a, b) = (TerminalId::from(1), TerminalId::from(2));
        let mut out = Vec::new();
        let now = Instant::now();
        // Overflow merged and never taken.
        flood(&p, a, 5);
        assert_eq!(p.remove_slot(a), Some(5));
        // Overflow taken but its warning withheld (inside the interval),
        // plus more merged since.
        flood(&p, b, 2);
        assert_eq!(p.take_at(b, &mut out, now), (drops(0, 2), Some(2)));
        flood(&p, b, 3);
        assert_eq!(p.take_at(b, &mut out, now), (drops(0, 3), None));
        flood(&p, b, 4);
        assert_eq!(p.remove_slot(b), Some(7));
        // Coalescing alone, and an unknown terminal, warn of nothing.
        p.merge(a, vec![TermEvent::Bell, TermEvent::Bell]);
        assert_eq!(p.remove_slot(a), None);
        assert_eq!(p.remove_slot(a), None);
    }
}
