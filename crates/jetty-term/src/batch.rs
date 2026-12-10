//! [`EventBatch`]: the bounded container one batch of PTY output writes its events and replies
//! into.

use crate::term::TermEvent;

/// The most shell marks ([`TermEvent::Shell`]) one [`EventBatch`] keeps; older ones are dropped.
pub const MAX_BATCH_SHELL_MARKS: usize = 64;
/// The most program status reports ([`TermEvent::ProgramStatus`]) one [`EventBatch`] keeps;
/// a report a newer one supersedes ([`jetty_core::StatusReport::supersedes`]) is dropped
/// first, then the oldest.
pub const MAX_BATCH_STATUS_REPORTS: usize = 64;
/// The most notifications ([`TermEvent::Notification`]) one [`EventBatch`] keeps; older ones are
/// dropped. It stays above the router's cap of 10 notifications per terminal per 10 s
/// (ADR-0019 D17, `NOTIFY_LIMIT` in `jetty-server`'s `router/status.rs`), so a burst in one
/// batch still reaches that cap.
pub const MAX_BATCH_NOTIFICATIONS: usize = 16;
/// The most events one [`EventBatch`] holds: one bell, the latest title (or title reset), the
/// latest working directory, and the shell marks, status reports and notifications it keeps.
pub const MAX_BATCH_EVENTS: usize =
    3 + MAX_BATCH_SHELL_MARKS + MAX_BATCH_STATUS_REPORTS + MAX_BATCH_NOTIFICATIONS;
/// The most reply bytes one [`EventBatch`] holds. A reply that does not fit whole is dropped,
/// and so is every later reply of the batch: a reply is never cut.
pub const MAX_BATCH_REPLY_BYTES: usize = 16 * 1024;

/// The events and query replies of one batch of PTY output, bounded whatever the output.
///
/// [`TermState::feed`](crate::TermState::feed) writes into it; the PTY reader owns one, feeds
/// every read of a batch into it and [`clear`](Self::clear)s it before the next batch. Per
/// batch it keeps one bell, the latest title or title reset, the latest working directory,
/// the newest [`MAX_BATCH_SHELL_MARKS`] shell marks, [`MAX_BATCH_STATUS_REPORTS`] status
/// reports and [`MAX_BATCH_NOTIFICATIONS`] notifications, and [`MAX_BATCH_REPLY_BYTES`] of
/// whole replies. The events it keeps stay in the byte order of what caused them.
///
/// It allocates on its first event and on its first reply, once each and to its bound, so its
/// capacity never grows past its bounds and a batch of plain output allocates nothing.
#[derive(Debug, Default)]
pub struct EventBatch {
    events: Vec<TermEvent>,
    /// How many events of each [`Kind`] `events` holds.
    counts: [usize; Kind::COUNT],
    replies: Vec<u8>,
    /// A reply was dropped, so every later reply of the batch is too.
    replies_closed: bool,
    dropped: usize,
}

/// The kinds of event, each with its own bound in an [`EventBatch`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bell,
    /// A title or a title reset: one slot.
    Title,
    Cwd,
    ShellMark,
    StatusReport,
    Notification,
}

impl Kind {
    /// How many kinds there are; `Notification` is the last.
    const COUNT: usize = Self::Notification as usize + 1;

    fn of(event: &TermEvent) -> Self {
        match event {
            TermEvent::Bell => Self::Bell,
            TermEvent::Title(_) | TermEvent::ResetTitle => Self::Title,
            TermEvent::Cwd(_) => Self::Cwd,
            TermEvent::Shell(_) => Self::ShellMark,
            TermEvent::ProgramStatus(_) => Self::StatusReport,
            TermEvent::Notification(_) => Self::Notification,
        }
    }

    /// How many events of this kind one batch keeps.
    const fn bound(self) -> usize {
        match self {
            Self::Bell | Self::Title | Self::Cwd => 1,
            Self::ShellMark => MAX_BATCH_SHELL_MARKS,
            Self::StatusReport => MAX_BATCH_STATUS_REPORTS,
            Self::Notification => MAX_BATCH_NOTIFICATIONS,
        }
    }

    fn matches(self, event: &TermEvent) -> bool {
        Self::of(event) == self
    }
}

impl EventBatch {
    /// An empty batch; it allocates nothing until an event or a reply arrives.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            events: Vec::new(),
            counts: [0; Kind::COUNT],
            replies: Vec::new(),
            replies_closed: false,
            dropped: 0,
        }
    }

    /// Empties the batch and restarts its bounds, keeping its buffers.
    pub fn clear(&mut self) {
        self.events.clear();
        self.counts = [0; Kind::COUNT];
        self.replies.clear();
        self.replies_closed = false;
        self.dropped = 0;
    }

    /// The events kept, in the byte order of what caused them.
    #[must_use]
    pub fn events(&self) -> &[TermEvent] {
        &self.events
    }

    /// Moves the events kept out of the batch, in order; the batch keeps its buffer. The
    /// replies, the drop count and the per-kind counts stay until [`clear`](Self::clear), so a
    /// kind drained below its bound keeps counting from where it was. A kind drained at its
    /// bound starts again from one at its next event (no event of it is left to drop), so it
    /// can keep up to its bound again; the buffer's capacity still never grows. The PTY reader
    /// drains once per batch, after its last read, so it never relies on this.
    pub fn drain_events(&mut self) -> std::vec::Drain<'_, TermEvent> {
        self.events.drain(..)
    }

    /// The bytes of the replies kept, whole and in the order of their queries.
    #[must_use]
    pub fn replies(&self) -> &[u8] {
        &self.replies
    }

    /// How many events and replies the bounds dropped since the batch was last cleared. Events
    /// replaced count too: a bell, title (or title reset) or working directory replaced by a
    /// later one of its kind, and a status report a later one supersedes, each count as dropped.
    #[must_use]
    pub fn dropped(&self) -> usize {
        self.dropped
    }

    /// Keeps `event`; when its kind is at its bound, the oldest of the kind is dropped, so the
    /// events kept stay in the order they came.
    pub(crate) fn push(&mut self, event: TermEvent) {
        if self.events.capacity() == 0 {
            self.events.reserve_exact(MAX_BATCH_EVENTS);
        }
        let kind = Kind::of(&event);
        if let TermEvent::ProgramStatus(newer) = &event {
            self.drop_superseded(newer);
        }
        let count = &mut self.counts[kind as usize];
        if *count < kind.bound() {
            *count += 1;
            self.events.push(event);
            return;
        }
        // A single slot is found from the end: a run of bells replaces the last event in place.
        let oldest = if kind.bound() == 1 {
            self.events.iter().rposition(|e| kind.matches(e))
        } else {
            self.events.iter().position(|e| kind.matches(e))
        };
        match oldest {
            Some(i) if i + 1 == self.events.len() => {
                self.dropped += 1;
                self.events[i] = event;
            }
            Some(i) => {
                self.dropped += 1;
                self.events.remove(i);
                self.events.push(event);
            }
            // No event of the kind is kept although its count is at the bound (they were drained
            // before a `clear`): nothing is dropped; keep this one and start the kind's count
            // again from it.
            None => {
                self.counts[kind as usize] = 1;
                self.events.push(event);
            }
        }
        debug_assert!(self.events.len() <= MAX_BATCH_EVENTS);
    }

    /// Drops the kept status reports `newer` supersedes (the status engine would overwrite
    /// them), so a flood on one id never pushes another id's report out of the bound.
    fn drop_superseded(&mut self, newer: &jetty_core::StatusReport) {
        let before = self.events.len();
        self.events
            .retain(|e| !matches!(e, TermEvent::ProgramStatus(old) if newer.supersedes(old)));
        let removed = before - self.events.len();
        // Saturates: the count is never below the reports kept, but an underflow here would panic
        // the PTY reader, so a count that drifted costs only its own accuracy.
        self.counts[Kind::StatusReport as usize] -=
            removed.min(self.counts[Kind::StatusReport as usize]);
        self.dropped += removed;
    }

    /// Keeps the reply `bytes` if it fits whole and no earlier reply of the batch was dropped.
    pub(crate) fn reply(&mut self, bytes: &[u8]) {
        if self.replies_closed || self.replies.len() + bytes.len() > MAX_BATCH_REPLY_BYTES {
            self.replies_closed = true;
            self.dropped += 1;
            return;
        }
        if self.replies.capacity() == 0 {
            self.replies.reserve_exact(MAX_BATCH_REPLY_BYTES);
        }
        self.replies.extend_from_slice(bytes);
    }
}

#[cfg(test)]
mod tests {
    use jetty_vt::{Event, Notification, NotifySource, ProgressReport, ProgressState, Sink};

    use super::{EventBatch, MAX_BATCH_EVENTS, MAX_BATCH_REPLY_BYTES, MAX_BATCH_SHELL_MARKS};
    use crate::TermEvent;
    use crate::events::Events;
    use crate::notify::Osc99;

    fn notification(source: NotifySource, title: &[u8], body: &[u8]) -> Event {
        Event::Notification(Notification {
            source,
            title: title.to_vec(),
            body: body.to_vec(),
        })
    }

    #[test]
    fn a_batch_with_no_events_allocates_nothing() {
        let mut b = EventBatch::new();
        let mut osc99 = Osc99::default();
        let mut sink = Events::new(&mut b, &mut osc99);
        sink.event(Event::Progress(ProgressReport {
            state: ProgressState::Set,
            percent: Some(50),
        }));
        sink.event(Event::Cwd(b"http://h/x".to_vec()));
        assert_eq!((b.events.capacity(), b.replies.capacity()), (0, 0));
    }

    /// One of every kind of event, `n` times over, and as many replies.
    fn flood(n: usize) -> Vec<Event> {
        let mut events = Vec::new();
        for i in 0..n {
            events.extend([
                Event::Bell,
                Event::Title(format!("t{i}")),
                Event::TitleReset,
                Event::Cwd(format!("file:///d{i}").into_bytes()),
                Event::ShellMark(jetty_vt::ShellMark {
                    protocol: jetty_vt::MarkProtocol::Osc133,
                    kind: b'C',
                    fields: vec![format!("cmdline_url=c{i}").into_bytes()],
                }),
                Event::ProgramStatus(format!("state=idle:id=r{i}").into_bytes()),
                notification(NotifySource::Osc9, b"", format!("n{i}").as_bytes()),
                Event::Reply(b"\x1b[0n".to_vec()),
                Event::ProgramStatusQuery,
            ]);
        }
        events
    }

    #[test]
    fn the_capacity_never_grows_past_the_bounds() {
        assert_eq!(MAX_BATCH_EVENTS, 3 + 64 + 64 + 16);
        let mut b = EventBatch::new();
        let mut osc99 = Osc99::default();
        // `reserve_exact` promises at least the bound; what matters is that a flood never grows it.
        let mut first = None;
        for _ in 0..3 {
            let mut sink = Events::new(&mut b, &mut osc99);
            for e in flood(10_000) {
                sink.event(e);
            }
            assert_eq!(b.events.len(), MAX_BATCH_EVENTS);
            assert!(b.events.capacity() >= MAX_BATCH_EVENTS);
            assert!(b.replies.len() <= MAX_BATCH_REPLY_BYTES);
            assert!(b.replies.capacity() >= MAX_BATCH_REPLY_BYTES);
            let now = (b.events.capacity(), b.replies.capacity());
            assert_eq!(*first.get_or_insert(now), now, "a flood grew the buffers");
            b.clear();
        }
    }

    #[test]
    fn a_push_after_a_drain_is_kept_and_counts_no_drop() {
        let mut b = EventBatch::new();
        b.push(TermEvent::Bell);
        b.push(TermEvent::Bell);
        assert_eq!(b.dropped(), 1);
        let capacity = b.events.capacity();
        assert_eq!(b.drain_events().collect::<Vec<_>>(), [TermEvent::Bell]);
        // The bell's count is still at its bound, but no bell is kept: nothing is dropped, and the
        // kind starts again from one.
        b.push(TermEvent::Bell);
        assert_eq!((b.events(), b.dropped()), (&[TermEvent::Bell][..], 1));
        // Its bound applies again from there.
        b.push(TermEvent::Bell);
        assert_eq!((b.events(), b.dropped()), (&[TermEvent::Bell][..], 2));
        // Drained marks start again from one too; the kept events never pass the bound.
        for _ in 0..2 * MAX_BATCH_SHELL_MARKS {
            b.push(mark());
        }
        b.drain_events();
        for _ in 0..2 * MAX_BATCH_SHELL_MARKS {
            b.push(mark());
        }
        assert_eq!(b.events().len(), MAX_BATCH_SHELL_MARKS);
        assert_eq!(b.dropped(), 2 + 2 * MAX_BATCH_SHELL_MARKS);
        assert_eq!(
            b.events.capacity(),
            capacity,
            "draining never grows the buffer"
        );
    }

    fn report(id: Option<&str>, state: jetty_core::ReportState, n: usize) -> TermEvent {
        TermEvent::ProgramStatus(jetty_core::StatusReport {
            state,
            id: id.map(str::to_owned),
            app: None,
            title: None,
            msg: Some(n.to_string()),
        })
    }

    fn reports(b: &EventBatch) -> Vec<(Option<&str>, jetty_core::ReportState, &str)> {
        b.events()
            .iter()
            .filter_map(|e| match e {
                TermEvent::ProgramStatus(r) => {
                    Some((r.id.as_deref(), r.state, r.msg.as_deref().unwrap_or("")))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_flood_on_one_id_keeps_another_ids_report() {
        use jetty_core::ReportState::Working;
        let mut b = EventBatch::new();
        b.push(report(Some("a"), Working, 0));
        for n in 0..100 {
            b.push(report(Some("b"), Working, n));
        }
        assert_eq!(
            reports(&b),
            [(Some("a"), Working, "0"), (Some("b"), Working, "99")]
        );
        // The 99 superseded reports of "b" count as dropped.
        assert_eq!(b.dropped(), 99);
    }

    #[test]
    fn a_superseded_report_leaves_the_other_kinds_in_order() {
        use jetty_core::ReportState::Working;
        let mut b = EventBatch::new();
        b.push(mark());
        b.push(report(Some("a"), Working, 0));
        b.push(TermEvent::Bell);
        b.push(report(Some("a"), Working, 1));
        let kinds: Vec<&str> = b
            .events()
            .iter()
            .map(|e| match e {
                TermEvent::Shell(_) => "shell",
                TermEvent::Bell => "bell",
                TermEvent::ProgramStatus(_) => "report",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["shell", "bell", "report"]);
        assert_eq!(reports(&b), [(Some("a"), Working, "1")]);
        assert_eq!(b.dropped(), 1);
    }

    #[test]
    fn a_clear_stays_and_a_later_working_does_not_replace_it() {
        use jetty_core::ReportState::{Clear, Working};
        let mut b = EventBatch::new();
        b.push(report(Some("x"), Working, 1));
        b.push(report(Some("x"), Clear, 2));
        b.push(report(Some("x"), Working, 3));
        assert_eq!(
            reports(&b),
            [(Some("x"), Clear, "2"), (Some("x"), Working, "3")]
        );
        b.push(report(Some("x"), Clear, 4));
        assert_eq!(
            reports(&b),
            [(Some("x"), Working, "3"), (Some("x"), Clear, "4")]
        );
    }

    #[test]
    fn reports_with_no_id_coalesce_among_themselves() {
        use jetty_core::ReportState::Working;
        let mut b = EventBatch::new();
        b.push(report(Some("a"), Working, 0));
        for n in 0..100 {
            b.push(report(None, Working, n));
        }
        assert_eq!(
            reports(&b),
            [(Some("a"), Working, "0"), (None, Working, "99")]
        );
    }

    #[test]
    fn more_than_the_cap_of_distinct_ids_keeps_the_newest() {
        use jetty_core::ReportState::Working;
        let mut b = EventBatch::new();
        for n in 0..100 {
            b.push(report(Some(&format!("i{n}")), Working, n));
        }
        let kept = reports(&b);
        assert_eq!(kept.len(), super::MAX_BATCH_STATUS_REPORTS);
        assert_eq!(kept[0].0, Some("i36"));
        assert_eq!(kept[63].0, Some("i99"));
    }

    fn mark() -> TermEvent {
        TermEvent::Shell(jetty_core::ShellMark {
            kind: jetty_core::MarkKind::PromptStart,
            nonce: None,
        })
    }
}
