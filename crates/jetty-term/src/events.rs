//! The engine's events, turned into [`TermEvent`]s under Jetty's policies.

use jetty_core::MAX_COMMAND_LEN;
use jetty_protocol::MAX_TITLE;
use jetty_vt::{Event, Notification, NotifySource, Sink};

use crate::decode::percent_decode;
use crate::marks::push_shell_marks;
use crate::notify::{Osc99, osc9, osc777};
use crate::program_status::{CAPABILITY_REPLY, parse_program_status};
use crate::term::TermEvent;

/// The longest OSC 7 URL accepted; longer ones are dropped.
const MAX_CWD_URL_BYTES: usize = 4 * MAX_COMMAND_LEN + 1024;

/// The most shell marks ([`TermEvent::Shell`]) one [`EventBatch`] keeps; older ones are dropped.
pub const MAX_BATCH_SHELL_MARKS: usize = 64;
/// The most program status reports ([`TermEvent::ProgramStatus`]) one [`EventBatch`] keeps;
/// older ones are dropped.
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
    /// replies, the drop count and the per-kind counts stay until [`clear`](Self::clear): only
    /// `clear` restarts the bounds, so draining mid-batch does not widen them.
    pub fn drain_events(&mut self) -> std::vec::Drain<'_, TermEvent> {
        self.events.drain(..)
    }

    /// The bytes of the replies kept, whole and in the order of their queries.
    #[must_use]
    pub fn replies(&self) -> &[u8] {
        &self.replies
    }

    /// How many events and replies the bounds dropped since the batch was last cleared; a
    /// title or working directory replaced by a later one counts as dropped.
    #[must_use]
    pub fn dropped(&self) -> usize {
        self.dropped
    }

    /// Keeps `event`; when its kind is at its bound, the oldest of the kind is dropped, so the
    /// events kept stay in the order they came.
    fn push(&mut self, event: TermEvent) {
        if self.events.capacity() == 0 {
            self.events.reserve_exact(MAX_BATCH_EVENTS);
        }
        let kind = Kind::of(&event);
        let count = &mut self.counts[kind as usize];
        if *count < kind.bound() {
            *count += 1;
            self.events.push(event);
            return;
        }
        self.dropped += 1;
        // A single slot is found from the end: a run of bells replaces the last event in place.
        let oldest = if kind.bound() == 1 {
            self.events.iter().rposition(|e| kind.matches(e))
        } else {
            self.events.iter().position(|e| kind.matches(e))
        };
        match oldest {
            Some(i) if i + 1 == self.events.len() => self.events[i] = event,
            Some(i) => {
                self.events.remove(i);
                self.events.push(event);
            }
            // No event of the kind is kept although its count is at the bound (they were drained
            // before a `clear`): keep this one and set the kind's count to it.
            None => {
                self.counts[kind as usize] = 1;
                self.events.push(event);
            }
        }
        debug_assert!(self.events.len() <= MAX_BATCH_EVENTS);
    }

    /// Keeps the reply `bytes` if it fits whole and no earlier reply of the batch was dropped.
    fn reply(&mut self, bytes: &[u8]) {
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

/// A [`Sink`] that writes the [`TermEvent`]s and replies the engine's events stand for into an
/// [`EventBatch`], in order.
pub(crate) struct Events<'a> {
    out: &'a mut EventBatch,
    osc99: &'a mut Osc99,
}

impl<'a> Events<'a> {
    /// A sink writing into `out`, assembling OSC 99 chunks in `osc99`.
    #[must_use]
    pub(crate) fn new(out: &'a mut EventBatch, osc99: &'a mut Osc99) -> Self {
        Self { out, osc99 }
    }
}

impl Sink for Events<'_> {
    fn event(&mut self, event: Event) {
        match event {
            Event::Reply(bytes) => self.out.reply(&bytes),
            Event::ProgramStatusQuery => self.out.reply(CAPABILITY_REPLY),
            Event::Bell => self.out.push(TermEvent::Bell),
            Event::Title(title) => {
                let title = sanitize_title(&title);
                self.out.push(if title.is_empty() {
                    TermEvent::ResetTitle
                } else {
                    TermEvent::Title(title)
                });
            }
            Event::TitleReset => self.out.push(TermEvent::ResetTitle),
            Event::Cwd(url) => {
                if let Some(path) = cwd(&url) {
                    self.out.push(TermEvent::Cwd(path));
                }
            }
            Event::ShellMark(mark) => push_shell_marks(&mark, |e| self.out.push(e)),
            Event::ProgramStatus(payload) => {
                if let Some(report) = parse_program_status(&payload) {
                    self.out.push(TermEvent::ProgramStatus(report));
                }
            }
            Event::Notification(Notification {
                source,
                title,
                body,
            }) => {
                let parsed = match source {
                    NotifySource::Osc9 => osc9(&body),
                    NotifySource::Osc777 => osc777(&title, &body),
                };
                if let Some(n) = parsed {
                    self.out.push(TermEvent::Notification(n));
                }
            }
            Event::KittyNotification { metadata, payload } => {
                if let Some(n) = self.osc99.feed(&metadata, &payload) {
                    self.out.push(TermEvent::Notification(n));
                }
            }
            // Progress is shown with #63; the icon name is never shown. Events added later are
            // ignored until Jetty has a use for them.
            _ => {}
        }
    }
}

/// Accepts `file://<host>/<percent-encoded absolute path>`; the host is ignored.
pub(crate) fn cwd(url: &[u8]) -> Option<String> {
    if url.len() > MAX_CWD_URL_BYTES {
        return None;
    }
    let rest = url.strip_prefix(b"file://")?;
    let slash = rest.iter().position(|&b| b == b'/')?;
    let path = String::from_utf8(percent_decode(&rest[slash..])?).ok()?;
    (!path.chars().any(char::is_control)).then_some(path)
}

/// Strips C0 (including ESC and DEL) and C1 control characters and caps the title at
/// [`MAX_TITLE`] characters.
#[must_use]
pub fn sanitize_title(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE)
        .collect()
}

#[cfg(test)]
mod tests {
    use jetty_core::{NotifySource as Source, ReportState, StatusReport};
    use jetty_protocol::MAX_TITLE;
    use jetty_vt::{Event, Notification, NotifySource, ProgressReport, ProgressState, Sink};

    use super::{EventBatch, Events, MAX_BATCH_EVENTS, MAX_BATCH_REPLY_BYTES, MAX_CWD_URL_BYTES};
    use crate::TermEvent;
    use crate::notify::Osc99;
    use crate::program_status::CAPABILITY_REPLY;

    fn batch(events: impl IntoIterator<Item = Event>) -> EventBatch {
        let mut out = EventBatch::new();
        let mut osc99 = Osc99::default();
        let mut sink = Events::new(&mut out, &mut osc99);
        for e in events {
            sink.event(e);
        }
        out
    }

    fn run(events: impl IntoIterator<Item = Event>) -> Vec<TermEvent> {
        batch(events).events().to_vec()
    }

    #[test]
    fn replies_and_the_status_query_answer_keep_their_order() {
        let b = batch([
            Event::Reply(b"\x1b[0n".to_vec()),
            Event::ProgramStatusQuery,
            Event::Reply(b"\x1b[1;1R".to_vec()),
        ]);
        assert_eq!(b.events(), []);
        assert_eq!(
            b.replies(),
            [b"\x1b[0n".as_slice(), CAPABILITY_REPLY, b"\x1b[1;1R"].concat()
        );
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
                Event::ProgramStatus(b"state=idle".to_vec()),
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
        for _ in 0..3 {
            let mut sink = Events::new(&mut b, &mut osc99);
            for e in flood(10_000) {
                sink.event(e);
            }
            assert_eq!(b.events.len(), MAX_BATCH_EVENTS);
            assert_eq!(b.events.capacity(), MAX_BATCH_EVENTS);
            assert!(b.replies.len() <= MAX_BATCH_REPLY_BYTES);
            assert_eq!(b.replies.capacity(), MAX_BATCH_REPLY_BYTES);
            b.clear();
        }
    }

    #[test]
    fn titles_are_sanitised_and_an_empty_one_resets() {
        let title = |t: &str| run([Event::Title(t.to_owned())]);
        assert_eq!(title("a\u{85}b"), [TermEvent::Title("ab".into())]);
        assert_eq!(title(""), [TermEvent::ResetTitle]);
        assert_eq!(title("\u{7}"), [TermEvent::ResetTitle]);
        assert_eq!(run([Event::TitleReset]), [TermEvent::ResetTitle]);
        assert_eq!(
            title(&"t".repeat(1000)),
            [TermEvent::Title("t".repeat(MAX_TITLE))]
        );
    }

    #[test]
    fn cwd_takes_the_path_of_a_file_url_from_any_host() {
        let cwd = |u: &[u8]| run([Event::Cwd(u.to_vec())]);
        assert_eq!(
            cwd(b"file://h/home/u/my%20dir"),
            [TermEvent::Cwd("/home/u/my dir".into())]
        );
        assert_eq!(cwd(b"file:///tmp/a"), [TermEvent::Cwd("/tmp/a".into())]);
        assert_eq!(cwd(b"http://h/x"), []);
        assert_eq!(cwd(b"file://h"), []);
        assert_eq!(cwd(b"file://h/a%zz"), []);
        assert_eq!(cwd(b"file://h/a%00b"), []);
        let mut long = b"file:///".to_vec();
        long.resize(long.len() + MAX_CWD_URL_BYTES, b'a');
        assert_eq!(cwd(&long), []);
    }

    #[test]
    fn status_reports_are_validated_here() {
        let status = |p: &[u8]| run([Event::ProgramStatus(p.to_vec())]);
        assert_eq!(
            status(b"state=working:progress=40"),
            [TermEvent::ProgramStatus(StatusReport {
                state: ReportState::Working,
                id: None,
                kind: None,
                progress: Some(40),
                app: None,
                title: None,
                msg: None,
            })]
        );
        assert_eq!(status(b"state=nope"), []);
    }

    fn notification(source: NotifySource, title: &[u8], body: &[u8]) -> Event {
        Event::Notification(Notification {
            source,
            title: title.to_vec(),
            body: body.to_vec(),
        })
    }

    fn only_notification(events: Vec<TermEvent>) -> jetty_core::TerminalNotification {
        match <[TermEvent; 1]>::try_from(events) {
            Ok([TermEvent::Notification(n)]) => n,
            other => panic!("expected one notification, got {other:?}"),
        }
    }

    #[test]
    fn notifications_map_by_source() {
        let n = only_notification(run([notification(
            NotifySource::Osc9,
            b"",
            b"Build finished",
        )]));
        assert_eq!(
            (n.source, n.title, n.body.as_str()),
            (Source::Osc9, None, "Build finished")
        );

        let n = only_notification(run([notification(NotifySource::Osc777, b"T", b"B")]));
        assert_eq!(
            (n.source, n.title.as_deref(), n.body.as_str()),
            (Source::Osc777, Some("T"), "B")
        );
    }

    #[test]
    fn kitty_chunks_assemble_across_events() {
        let chunk = |metadata: &[u8], payload: &[u8]| Event::KittyNotification {
            metadata: metadata.to_vec(),
            payload: payload.to_vec(),
        };
        assert_eq!(run([chunk(b"i=1:d=0", b"Hi")]), []);
        let n = only_notification(run([
            chunk(b"i=1:d=0", b"Hi"),
            chunk(b"i=1:p=body", b"there"),
        ]));
        assert_eq!(
            (n.source, n.title.as_deref(), n.body.as_str()),
            (Source::Osc99, Some("Hi"), "there")
        );
    }

    #[test]
    fn progress_and_icon_names_are_not_forwarded() {
        assert_eq!(
            run([
                Event::Progress(ProgressReport {
                    state: ProgressState::Set,
                    percent: Some(50),
                }),
                Event::IconName("x".into()),
                Event::IconNameReset,
                Event::Bell,
            ]),
            [TermEvent::Bell]
        );
    }
}
