//! A client's session thread: owns its [`PushPacer`] and every write to its
//! socket.
//!
//! It sleeps until one of: a router message, pacing feedback from the reader,
//! a damage wake-up, or the pacer's deadline. When the pacer allows a push it
//! snapshots each dirty visible terminal under that terminal's lock, encodes
//! the rows outside the lock and writes one `TermUpdate` per terminal. All
//! updates of one push share a `seq`; the pacer counts the push once.
//!
//! With the latency trace on, the push also logs which update answered a
//! key (see `crate::latency`).
//!
//! It also answers the window's queries of its terminals' text, in the order
//! the router handed them over, a step at a time between looks at its other
//! inputs (see `queries`).
//!
//! A panic in one terminal's snapshot or encode is contained (standards §2):
//! the push skips that terminal and sends the others, the session never
//! reads it again, and the router is told once, so it stops the terminal. A
//! panic in a query step is contained the same way.
//!
//! A stuck client stalls only this thread: the router and the PTY readers
//! never wait for it. Conversely, a terminal whose PTY reader holds its lock
//! for a long batch does not hold up this client's other messages: the lock
//! is awaited in short slices, writing queued router messages in between.

use std::any::Any;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvError, Sender, select};
use jetty_core::{PushPacer, TerminalId, WindowId};
use jetty_protocol::{EncodedRow, Pos, RowBuilder, ServerMsg, TermUpdate, write_msg};
use jetty_term::{DamageKind, RawRows, TermState, encode_rows};
use parking_lot::Mutex;
use parking_lot::MutexGuard;

use crate::client::{Control, Inbox, Latest, Outgoing, SharedStream, Shown};
use crate::damage::ClientDamage;
use crate::latency::KeyStamps;
use crate::query::{Answer, Query};
use crate::router::{RouterMsg, panic_text};
use queries::Queries;

mod queries;

/// How long one attempt to take a terminal lock waits before queued router
/// messages are written.
const LOCK_SLICE: Duration = Duration::from_millis(1);

/// A terminal this client currently shows.
struct Visible {
    id: TerminalId,
    state: Arc<Mutex<TermState>>,
    /// The next update must carry every row (newly shown, or an update was
    /// dropped).
    needs_full: bool,
    /// Whether this session consumed the terminal's damage at its last
    /// update (see `crate::damage`). Becoming the consumer forces a full
    /// update: damage the previous consumer took is not in this one.
    primary: bool,
    /// The value of `sync_releases` at this session's last snapshot of the
    /// terminal.
    seen_releases: u64,
}

/// Buffers reused by every push. Not allocation-free yet: each push still
/// allocates the encoded rows, and `write_msg` allocates a frame buffer per
/// message (plan 19 removes both).
struct Scratch {
    rows: Vec<u16>,
    raw: RawRows,
    builder: RowBuilder,
    encoded: Vec<EncodedRow>,
    /// Row starts, recycled from the update last written.
    row_starts: Vec<Pos>,
}

impl Scratch {
    fn new() -> Self {
        Self {
            rows: Vec::new(),
            raw: RawRows::new(),
            builder: RowBuilder::new(),
            encoded: Vec::new(),
            row_starts: Vec::new(),
        }
    }
}

enum Event {
    Out(Result<Outgoing, RecvError>),
    Ctl(Result<Control, RecvError>),
    Wake,
    Timeout,
}

pub(crate) struct Session {
    window: WindowId,
    stream: SharedStream,
    /// The router's messages (workspace views coalesced).
    out: Inbox,
    ctl: Receiver<Control>,
    wake: Receiver<()>,
    damage: Arc<ClientDamage>,
    /// Pacer time is measured from here (server start).
    epoch: Instant,
    pacer: PushPacer,
    seq: u64,
    visible: Vec<Visible>,
    /// Visible terminals with damage not yet pushed.
    pending: Vec<TerminalId>,
    /// Visibility changes received in the middle of a push, applied after it.
    deferred: Vec<Vec<Shown>>,
    scratch: Scratch,
    /// The latency trace's key stamps, shared with the router.
    latency: Arc<KeyStamps>,
    /// The router's inbox, for reporting a terminal whose snapshot or query
    /// step panicked.
    router: Sender<RouterMsg>,
    /// Terminals whose snapshot or query step panicked: never shown or read
    /// again (the router stops them).
    panicked: Vec<TerminalId>,
    /// The window's queries not yet answered.
    queries: Queries,
}

impl Session {
    #[expect(
        clippy::too_many_arguments,
        reason = "the client's channels and shared state, each stored once; a struct would only rename them"
    )]
    pub(crate) fn new(
        window: WindowId,
        stream: SharedStream,
        out: Inbox,
        ctl: Receiver<Control>,
        wake: Receiver<()>,
        damage: Arc<ClientDamage>,
        epoch: Instant,
        latency: Arc<KeyStamps>,
        router: Sender<RouterMsg>,
    ) -> Self {
        Self {
            window,
            stream,
            out,
            ctl,
            wake,
            damage,
            epoch,
            pacer: PushPacer::new(),
            seq: 0,
            visible: Vec::new(),
            pending: Vec::new(),
            deferred: Vec::new(),
            scratch: Scratch::new(),
            latency,
            router,
            panicked: Vec::new(),
            queries: Queries::new(),
        }
    }

    /// Runs until the reader or the router lets go of this client, or a write
    /// fails. Dropping the session (also on panic) shuts the socket down, so
    /// the reader ends and the router forgets the client.
    pub(crate) fn run(mut self) {
        let _span = tracing::info_span!("client", window = self.window.get()).entered();
        loop {
            for list in std::mem::take(&mut self.deferred) {
                self.show(list);
            }
            self.collect_damage();
            let now = self.epoch.elapsed();
            let wait = self.wait_time(now);
            let result = if wait == Some(Duration::ZERO) {
                self.push(now).map(|()| true)
            } else if self.queries.is_empty() {
                let event = self.next_event(wait);
                self.handle(event)
            } else {
                // Queries wait: the events ready now (at least one look,
                // without sleeping), then one query step.
                self.turn_with(&mut Query::step)
            };
            match result {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    tracing::debug!(error = %e, "client write failed");
                    break;
                }
            }
        }
        tracing::debug!("session ended");
    }

    /// One turn while queries wait: handles every event ready now (in arrival
    /// order, query hand-overs joining the queue in order), then takes one
    /// query step. The drain handles at most as many events as were queued at
    /// the look, so a window flooding messages cannot starve its own query:
    /// what arrives meanwhile waits for the next turn. It looks at least once
    /// even with nothing queued: a disconnected channel counts no events but is
    /// ready, so a reader or router that let go is seen while queries run.
    /// `Ok(false)` once the reader or the router has let go of this client.
    fn turn_with(
        &mut self,
        step: &mut impl FnMut(&mut Query, &TermState) -> Option<Answer>,
    ) -> io::Result<bool> {
        // Messages, controls and wake signals ready now, and one look for a
        // disconnect, which `len` does not count.
        let mut ready = (self.out.rx.len() + self.ctl.len() + self.wake.len()).max(1);
        while ready > 0 {
            ready -= 1;
            match self.next_event(Some(Duration::ZERO)) {
                Event::Timeout => break,
                event => {
                    if !self.handle(event)? {
                        return Ok(false);
                    }
                }
            }
        }
        self.query_step_with(step).map(|()| true)
    }

    /// Acts on one event. `Ok(false)` once the reader or the router has let
    /// go of this client.
    fn handle(&mut self, event: Event) -> io::Result<bool> {
        match event {
            Event::Out(Ok(Outgoing::Msg(m))) => {
                self.out.latest.uncount(&m);
                write_or_drop(&mut self.stream, &m)?;
            }
            Event::Out(Ok(Outgoing::Close(m))) => return Err(closing(&mut self.stream, &m)),
            Event::Out(Ok(Outgoing::Latest)) => write_latest(&mut self.stream, &self.out.latest)?,
            Event::Out(Ok(Outgoing::Show(list))) => self.show(list),
            Event::Out(Ok(Outgoing::Query(q))) => {
                self.queries
                    .arrive(*q, &mut self.stream, &self.out.latest)?;
            }
            Event::Ctl(Ok(Control::Pace(hz))) => self.pacer.set_refresh_hz(hz),
            Event::Ctl(Ok(Control::FrameDone { seq, draw_ms })) => {
                self.pacer.frame_done(seq, draw_ms);
            }
            Event::Out(Err(RecvError)) | Event::Ctl(Err(RecvError)) => return Ok(false),
            Event::Wake | Event::Timeout => {}
        }
        Ok(true)
    }

    /// Moves new damage into `pending`, keeping only visible terminals.
    fn collect_damage(&mut self) {
        self.damage.take_into(&mut self.pending);
        let visible = &self.visible;
        self.pending.retain(|t| visible.iter().any(|v| v.id == *t));
    }

    /// How long to sleep: `None` without a deadline (nothing to push, the
    /// credit window is full, or the deadline overflowed), `Some(ZERO)` to
    /// push right now.
    fn wait_time(&self, now: Duration) -> Option<Duration> {
        if self.pending.is_empty() {
            return None;
        }
        match self.pacer.ready_at(now) {
            Some(at) if at != Duration::MAX => Some(at.saturating_sub(now)),
            _ => None,
        }
    }

    fn next_event(&self, wait: Option<Duration>) -> Event {
        if let Some(d) = wait {
            select! {
                recv(self.out.rx) -> m => Event::Out(m),
                recv(self.ctl) -> m => Event::Ctl(m),
                recv(self.wake) -> _ => Event::Wake,
                default(d) => Event::Timeout,
            }
        } else {
            select! {
                recv(self.out.rx) -> m => Event::Out(m),
                recv(self.ctl) -> m => Event::Ctl(m),
                recv(self.wake) -> _ => Event::Wake,
            }
        }
    }

    /// Replaces the visible set; newly visible terminals get a full update.
    /// A terminal whose snapshot panicked stays out of it.
    fn show(&mut self, list: Vec<Shown>) {
        let old = std::mem::take(&mut self.visible);
        for s in list {
            if self.panicked.contains(&s.id) {
                continue;
            }
            let before = old.iter().find(|v| v.id == s.id);
            if before.is_none() && !self.pending.contains(&s.id) {
                self.pending.push(s.id);
            }
            self.visible.push(Visible {
                id: s.id,
                state: s.state,
                needs_full: before.is_none_or(|v| v.needs_full),
                primary: before.is_some_and(|v| v.primary),
                seen_releases: before.map_or(0, |v| v.seen_releases),
            });
        }
        let visible = &self.visible;
        self.pending.retain(|t| visible.iter().any(|v| v.id == *t));
    }

    /// Pushes every pending terminal as one paced batch sharing `seq`.
    fn push(&mut self, now: Duration) -> io::Result<()> {
        self.push_with(now, &mut snapshot)
    }

    /// [`push`](Self::push) with any snapshot of one terminal, so a panic in
    /// it can be tested.
    fn push_with(&mut self, now: Duration, snap: &mut impl Snapshot) -> io::Result<()> {
        let seq = self.seq + 1;
        let mut sent = false;
        let mut result = Ok(());
        let mut pending = std::mem::take(&mut self.pending);
        let mut retry = Vec::new();
        for id in pending.drain(..) {
            let Some(v) = self.visible.iter_mut().find(|v| v.id == id) else {
                continue;
            };
            let guard = match lock_responsive(
                &v.state,
                &mut self.stream,
                &self.out,
                &mut self.deferred,
                &mut self.queries,
                None,
            ) {
                Ok(Some(g)) => g,
                // Only a query's wait gives up, and this wait is not one; were
                // it to, the terminal's damage stays pending, never dropped.
                // Were this ever reached it would busy-loop on a zero wait:
                // it is unreachable, as `lock_responsive` returns `Ok(None)`
                // only for queries.
                Ok(None) => {
                    retry.push(id);
                    continue;
                }
                Err(e) => {
                    result = Err(e);
                    break;
                }
            };
            // Asked under the terminal's lock (see `crate::damage`).
            let primary = self.damage.is_primary(v.id);
            if primary && !v.primary {
                v.needs_full = true;
            }
            v.primary = primary;
            let full = (&mut v.needs_full, &mut v.seen_releases, primary);
            // Under the terminal's lock, before its state is read.
            let queued = self.latency.on().then(jetty_platform::monotonic_ns);
            let now = Instant::now();
            let id = v.id;
            // Contained so one terminal's bug does not end this window's
            // session. What a panic leaves is safe to touch: the terminal's
            // lock is a `parking_lot` mutex, which unlocks on unwind and does
            // not poison, and this session never reads the terminal again;
            // `needs_full` belongs to its entry, which is dropped; and the
            // reused buffers are replaced (`skip_panicked`).
            let snapped = panic::catch_unwind(AssertUnwindSafe(|| {
                snap(guard, id, full, seq, now, &mut self.scratch)
            }));
            let update = match snapped {
                Ok(Some(update)) => update,
                Ok(None) => continue,
                Err(p) => {
                    self.skip_panicked(id, &*p);
                    continue;
                }
            };
            let mut out = WriteOutcome::default();
            match write_update(&mut self.stream, update, &mut out, &mut |w, m| {
                write_msg(w, m)
            }) {
                Ok(rows) => {
                    // Keep the row buffer for the next push.
                    self.scratch.encoded = rows;
                    self.scratch.row_starts = std::mem::take(&mut out.row_starts);
                    sent |= out.written > 0;
                    if out.dropped {
                        v.needs_full = true;
                    }
                    if let Some(queued) = queued
                        && out.written > 0
                    {
                        trace_answer(&self.latency, v.id, seq, queued);
                    }
                }
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        pending.clear();
        pending.append(&mut retry);
        self.pending = pending;
        if sent {
            self.seq = seq;
            self.pacer.pushed(seq, now);
        }
        result
    }

    /// After terminal `t`'s snapshot panicked: forgets the reused buffers
    /// and stops reading `t`.
    fn skip_panicked(&mut self, t: TerminalId, panic: &(dyn Any + Send)) {
        // The panic may have left any reused buffer half-written (rows
        // taken, a builder in the middle of a row): the next snapshot starts
        // from empty ones, as the first push did.
        self.scratch = Scratch::new();
        self.stop_reading(t, "snapshot", panic);
    }

    /// After work on terminal `t` (`what`) panicked: logs it, stops showing
    /// and reading `t` for good, and reports it to the router once, which
    /// stops the terminal.
    fn stop_reading(&mut self, t: TerminalId, what: &'static str, panic: &(dyn Any + Send)) {
        tracing::error!(
            terminal = t.get(),
            what,
            panic = panic_text(panic),
            "work on a terminal panicked; it is no longer read"
        );
        self.visible.retain(|v| v.id != t);
        if self.panicked.contains(&t) {
            return;
        }
        self.panicked.push(t);
        // The inbox is unbounded, so this never blocks; it fails only once
        // the router has ended, when the server is exiting anyway.
        let _ = self.router.send(RouterMsg::TermPanicked(t, what));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stream.shutdown();
    }
}

/// Logs the key that the update of `t` with `seq`, snapshotted at `queued`
/// and just written, answered, if any: one line per key (see
/// `crate::latency`).
fn trace_answer(latency: &KeyStamps, t: TerminalId, seq: u64, queued: u64) {
    if let Some(key) = latency.answer(t, queued) {
        let pushed = jetty_platform::monotonic_ns();
        tracing::info!(
            target: "jetty_latency",
            t = t.get(),
            seq,
            key,
            queued,
            pushed,
            "key answered"
        );
    }
}

/// What [`write_update`] did.
#[derive(Default)]
struct WriteOutcome {
    /// A row too large to frame was dropped.
    dropped: bool,
    /// Frames written.
    written: u32,
    /// The row-start buffer of the last update, for reuse.
    row_starts: Vec<Pos>,
}

/// Writes `update`, splitting it in halves while a frame is too large
/// (`InvalidData`). Every part keeps the same `seq` (duplicate acks are
/// ignored); the parts are partial (`full == false`) and together carry every
/// row. A single row that cannot fit is logged and dropped, and sets
/// `out.dropped`. `out.written` counts frames that reached the wire. Other errors propagate. Returns the row buffer for reuse.
fn write_update<W>(
    w: &mut W,
    update: TermUpdate,
    out: &mut WriteOutcome,
    write: &mut dyn FnMut(&mut W, &ServerMsg) -> io::Result<()>,
) -> io::Result<Vec<EncodedRow>> {
    let msg = ServerMsg::TermUpdate(update);
    let written = write(w, &msg);
    let ServerMsg::TermUpdate(mut u) = msg else {
        return Ok(Vec::new());
    };
    match written {
        Ok(()) => {
            out.written += 1;
            out.row_starts = std::mem::take(&mut u.row_starts);
            Ok(u.changed)
        }
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            if u.changed.len() < 2 {
                tracing::warn!(terminal = u.term.0, error = %e, "update dropped");
                out.dropped = true;
                out.row_starts = std::mem::take(&mut u.row_starts);
                u.changed.clear();
                return Ok(u.changed);
            }
            let tail = u.changed.split_off(u.changed.len() / 2);
            // `TermUpdate` is non-exhaustive: copy the header, then swap rows.
            let head = std::mem::take(&mut u.changed);
            let mut second = u.clone();
            second.changed = tail;
            second.full = false;
            u.changed = head;
            u.full = false;
            let mut head = write_update(w, u, out, write)?;
            let mut tail = write_update(w, second, out, write)?;
            head.append(&mut tail);
            Ok(head)
        }
        Err(e) => Err(e),
    }
}

/// Writes a non-update message. One too large to frame is logged and
/// dropped; other errors end the session. A dropped `SelectedText` is
/// replaced by an empty one: the client queues one copy target per request.
fn write_or_drop(stream: &mut SharedStream, msg: &ServerMsg) -> io::Result<()> {
    write_or_drop_with(msg, &mut |m| write_msg(&mut *stream, m))
}

/// [`write_or_drop`] over any message writer, so the drop path can be tested.
fn write_or_drop_with(
    msg: &ServerMsg,
    write: &mut impl FnMut(&ServerMsg) -> io::Result<()>,
) -> io::Result<()> {
    match write(msg) {
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            tracing::warn!(error = %e, "message dropped");
            if matches!(msg, ServerMsg::SelectedText { .. }) {
                write(&ServerMsg::SelectedText {
                    text: String::new(),
                })?;
            }
            Ok(())
        }
        r => r,
    }
}

/// Writes the coalesced workspace view and Recently closed list, if any.
fn write_latest(stream: &mut SharedStream, latest: &Latest) -> io::Result<()> {
    let mut msgs = Vec::new();
    latest.take_into(&mut msgs);
    for msg in &msgs {
        write_or_drop(stream, msg)?;
    }
    Ok(())
}

/// Writes the last message of a closing client and returns the error that
/// ends the session (and with it the connection).
fn closing(stream: &mut SharedStream, msg: &ServerMsg) -> io::Error {
    match write_or_drop(stream, msg) {
        Err(e) => e,
        Ok(()) => io::Error::new(io::ErrorKind::ConnectionAborted, "window closed"),
    }
}

/// Locks `state`, writing queued router messages while waiting: a PTY reader
/// feeding a large batch must not delay workspace views or replies.
/// Visibility changes are queued in `deferred` for after the current push or
/// query step, and queries join `queries` (answering any they supersede).
/// With `for_query`, the wait is for that query's step: `None` once a newer
/// search superseded it.
fn lock_responsive<'a>(
    state: &'a Mutex<TermState>,
    stream: &mut SharedStream,
    out: &Inbox,
    deferred: &mut Vec<Vec<Shown>>,
    queries: &mut Queries,
    for_query: Option<u64>,
) -> io::Result<Option<MutexGuard<'a, TermState>>> {
    loop {
        if let Some(guard) = state.try_lock_for(LOCK_SLICE) {
            return Ok(Some(guard));
        }
        while let Ok(m) = out.rx.try_recv() {
            match m {
                Outgoing::Msg(m) => {
                    out.latest.uncount(&m);
                    write_or_drop(stream, &m)?;
                }
                Outgoing::Latest => write_latest(stream, &out.latest)?,
                Outgoing::Show(list) => deferred.push(list),
                Outgoing::Close(m) => return Err(closing(stream, &m)),
                Outgoing::Query(q) => queries.arrive(*q, stream, &out.latest)?,
            }
        }
        if for_query.is_some_and(|id| queries.next_id() != Some(id)) {
            return Ok(None);
        }
    }
}

/// One terminal's snapshot, as [`snapshot`] takes it.
trait Snapshot:
    FnMut(
    MutexGuard<'_, TermState>,
    TerminalId,
    (&mut bool, &mut u64, bool),
    u64,
    Instant,
    &mut Scratch,
) -> Option<TermUpdate>
{
}

impl<F> Snapshot for F where
    F: FnMut(
        MutexGuard<'_, TermState>,
        TerminalId,
        (&mut bool, &mut u64, bool),
        u64,
        Instant,
        &mut Scratch,
    ) -> Option<TermUpdate>
{
}

/// Takes the terminal's damage and copies the changed rows under its lock
/// (`st`), then encodes them outside it. `None` if nothing changed. A
/// session that is not the terminal's damage consumer (`primary`, see
/// `crate::damage`) copies every row and leaves the damage alone.
/// `seen_releases` is the session's last value of `sync_releases`; `now` is
/// the time a synchronized update's deadline is measured against.
fn snapshot(
    mut st: MutexGuard<'_, TermState>,
    id: TerminalId,
    (needs_full, seen_releases, primary): (&mut bool, &mut u64, bool),
    seq: u64,
    now: Instant,
    s: &mut Scratch,
) -> Option<TermUpdate> {
    let mut u = TermUpdate::default();
    let (cols, rows) = st.size();
    let kind = if primary {
        st.take_damage(now, &mut s.rows)
    } else if st.sync_deadline().is_some_and(|deadline| deadline > now)
        && st.sync_releases() == *seen_releases
    {
        // Mid synchronized update: keep the previous frame, as
        // `take_damage` does; its end marks the terminal again. An
        // overdue deadline is no longer a hold, and an update released
        // since this session's last snapshot owes it a frame even if
        // another has begun.
        DamageKind::None
    } else {
        // Another session may take the damage: every row, damage untouched.
        s.rows.clear();
        s.rows.extend(0..rows);
        DamageKind::Full
    };
    // After `take_damage`, which may release an overdue update itself.
    *seen_releases = st.sync_releases();
    if *needs_full {
        s.rows.clear();
        s.rows.extend(0..rows);
    } else if kind == DamageKind::None {
        return None;
    }
    u.full = *needs_full || kind == DamageKind::Full;
    st.snapshot_rows(&s.rows, &mut s.raw);
    u.cols = cols;
    u.rows = rows;
    u.cursor = st.cursor();
    u.modes = st.modes();
    u.display_offset = st.display_offset();
    u.history = st.history();
    st.row_starts(&mut s.row_starts);
    u.oldest = st.oldest();
    drop(st);
    *needs_full = false;
    s.encoded.clear();
    encode_rows(&s.raw, &mut s.builder, &mut s.encoded);
    u.term = id.into();
    u.seq = seq;
    u.changed = std::mem::take(&mut s.encoded);
    u.row_starts = std::mem::take(&mut s.row_starts);
    Some(u)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{QueueBudget, outbox};
    use crossbeam_channel::{bounded, unbounded};
    use jetty_platform::{accept, connect_at, listen_at, set_read_timeout};
    use jetty_protocol::FrameReader;
    use jetty_term::EventBatch;

    fn scratch() -> Scratch {
        Scratch::new()
    }

    #[test]
    fn only_the_primary_takes_the_damage() {
        let state = Mutex::new(TermState::new(10, 3, 0));
        let t = TerminalId::from(1);
        let mut s = scratch();
        let (mut full, mut seen) = (false, 0);
        let now = Instant::now();
        // Whatever a new terminal starts with is taken.
        let _ = snapshot(
            state.lock(),
            t,
            (&mut full, &mut seen, true),
            1,
            now,
            &mut s,
        );
        state.lock().feed(b"hi", now, &mut EventBatch::new());

        // A session that is not the consumer: every row, damage left alone.
        let u = snapshot(
            state.lock(),
            t,
            (&mut full, &mut seen, false),
            2,
            now,
            &mut s,
        )
        .expect("an update");
        assert!(u.full);
        assert_eq!(u.changed.len(), 3);
        // The consumer still finds it, and takes it.
        let u = snapshot(
            state.lock(),
            t,
            (&mut full, &mut seen, true),
            3,
            now,
            &mut s,
        )
        .expect("damage left");
        assert!(!u.full && !u.changed.is_empty(), "{u:?}");
        assert!(
            snapshot(
                state.lock(),
                t,
                (&mut full, &mut seen, true),
                4,
                now,
                &mut s
            )
            .is_none()
        );
    }

    #[test]
    fn a_second_session_sees_an_expired_update_that_began_another() {
        let state = Mutex::new(TermState::new(10, 3, 0));
        let t = TerminalId::from(1);
        let mut s = scratch();
        // Every time is fixed: the program's feeds and the snapshots read the same clock values.
        let base = Instant::now();
        let at = |ms: u64| base + Duration::from_millis(ms);
        let (mut consumer_full, mut consumer_seen) = (false, 0);
        let (mut full, mut seen) = (false, 0);
        let _ = snapshot(
            state.lock(),
            t,
            (&mut consumer_full, &mut consumer_seen, true),
            1,
            at(0),
            &mut s,
        );
        state
            .lock()
            .feed(b"ab\x1b[?2026hX", at(3000), &mut EventBatch::new());
        assert!(
            snapshot(
                state.lock(),
                t,
                (&mut full, &mut seen, false),
                2,
                at(3000),
                &mut s
            )
            .is_none(),
            "held: the second session keeps its frame"
        );
        // The hold expires at a feed whose bytes end it and begin another.
        state
            .lock()
            .feed(b"\x1b[?2026lY\x1b[?2026h", at(4500), &mut EventBatch::new());
        assert!(state.lock().sync_deadline().is_some_and(|d| d > at(4500)));
        // The consumer takes the frame the expired hold owed.
        assert!(
            snapshot(
                state.lock(),
                t,
                (&mut consumer_full, &mut consumer_seen, true),
                3,
                at(4500),
                &mut s
            )
            .is_some()
        );
        let u = snapshot(
            state.lock(),
            t,
            (&mut full, &mut seen, false),
            4,
            at(4500),
            &mut s,
        )
        .expect("the released frame");
        assert!(u.full);
        assert!(
            snapshot(
                state.lock(),
                t,
                (&mut full, &mut seen, false),
                5,
                at(4500),
                &mut s
            )
            .is_none(),
            "no further release: the new update keeps the frame"
        );
    }

    fn fake_update(rows: u16) -> TermUpdate {
        let mut u = TermUpdate::default();
        u.seq = 7;
        u.rows = rows;
        u.full = true;
        u.cursor.col = 2;
        u.changed = (0..rows)
            .map(|index| {
                let mut r = EncodedRow::default();
                r.index = index;
                r
            })
            .collect();
        u
    }

    /// Refuses updates of more than 3 rows; records the rest.
    fn limited(sent: &mut Vec<TermUpdate>, m: &ServerMsg) -> io::Result<()> {
        let ServerMsg::TermUpdate(u) = m else {
            return Ok(());
        };
        if u.changed.len() > 3 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        sent.push(u.clone());
        Ok(())
    }

    #[test]
    fn oversized_update_is_split_not_dropped() {
        let mut sent: Vec<TermUpdate> = Vec::new();
        let mut out = WriteOutcome::default();
        let rows = write_update(&mut sent, fake_update(10), &mut out, &mut limited).expect("split");
        assert!(!out.dropped);
        assert_eq!(usize::try_from(out.written).ok(), Some(sent.len()));
        assert_eq!(rows.len(), 10);
        assert!(sent.iter().all(|u| u.changed.len() <= 3));
        assert!(
            sent.iter()
                .all(|u| !u.full && u.seq == 7 && u.cursor.col == 2)
        );
        let mut idx: Vec<u16> = sent
            .iter()
            .flat_map(|u| u.changed.iter().map(|r| r.index))
            .collect();
        idx.sort_unstable();
        assert_eq!(idx, (0..10).collect::<Vec<_>>());
    }

    #[test]
    fn unframeable_single_row_is_dropped_and_nothing_counts_as_written() {
        let mut sent: Vec<TermUpdate> = Vec::new();
        let mut out = WriteOutcome::default();
        let rows = write_update(&mut sent, fake_update(1), &mut out, &mut |_, _| {
            Err(io::ErrorKind::InvalidData.into())
        })
        .expect("drop is not an error");
        assert!(out.dropped);
        assert_eq!(out.written, 0);
        assert!(rows.is_empty() && sent.is_empty());
    }

    #[test]
    fn oversized_selected_text_is_answered_with_an_empty_one() {
        let mut sent: Vec<String> = Vec::new();
        let big = ServerMsg::SelectedText {
            text: "x".repeat(10),
        };
        write_or_drop_with(&big, &mut |m| {
            let ServerMsg::SelectedText { text } = m else {
                return Ok(());
            };
            if text.len() > 3 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            sent.push(text.clone());
            Ok(())
        })
        .expect("dropped, not an error");
        assert_eq!(sent, vec![String::new()]);
    }

    #[test]
    fn other_write_errors_end_the_push() {
        let mut sent: Vec<TermUpdate> = Vec::new();
        let mut out = WriteOutcome::default();
        let e = write_update(&mut sent, fake_update(2), &mut out, &mut |_, _| {
            Err(io::ErrorKind::BrokenPipe.into())
        })
        .expect_err("error");
        assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn queued_messages_are_written_while_waiting_for_a_terminal_lock() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("s.sock");
        let listener = listen_at(&path).expect("listen");
        let peer = connect_at(&path).expect("connect");
        set_read_timeout(&peer, Some(Duration::from_secs(5))).expect("timeout");
        let mut stream = SharedStream::new(accept(&listener).expect("accept"));

        let state = Mutex::new(TermState::new(80, 24, 0));
        let (out_tx, inbox) = outbox(QueueBudget::default());
        out_tx.show(Vec::new());
        assert!(out_tx.msg(ServerMsg::Notice { text: "hi".into() }));
        let (locked_tx, locked_rx) = bounded(0);
        let (release_tx, release_rx) = bounded::<()>(0);
        let mut deferred = Vec::new();
        let mut queries = Queries::new();

        std::thread::scope(|s| {
            // Stands in for a PTY reader holding the lock through a long batch.
            s.spawn(|| {
                let _guard = state.lock();
                locked_tx.send(()).expect("signal locked");
                release_rx.recv().expect("wait for release");
            });
            locked_rx.recv().expect("lock taken");
            let waiter = s.spawn(|| {
                lock_responsive(
                    &state,
                    &mut stream,
                    &inbox,
                    &mut deferred,
                    &mut queries,
                    None,
                )
                .is_ok_and(|g| g.is_some())
            });
            // The Notice must arrive while the lock is still held elsewhere.
            // Release before asserting so a regression fails, not hangs.
            let got = FrameReader::new(&peer).read_msg::<ServerMsg>();
            release_tx.send(()).expect("release");
            assert!(waiter.join().expect("waiter"));
            match got {
                Ok(Some(ServerMsg::Notice { text })) => assert_eq!(text, "hi"),
                other => panic!("expected the queued Notice while locked, got {other:?}"),
            }
        });
        assert_eq!(deferred.len(), 1, "Show is deferred, not applied mid-push");
    }

    /// The latency trace: the update written after a key answers it, so the
    /// key is no longer pending.
    #[test]
    fn a_written_update_answers_the_key_before_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("s.sock");
        let listener = listen_at(&path).expect("listen");
        let peer = connect_at(&path).expect("connect");
        set_read_timeout(&peer, Some(Duration::from_secs(5))).expect("timeout");
        let stream = SharedStream::new(accept(&listener).expect("accept"));
        let (_out, inbox) = outbox(QueueBudget::default());
        let (_ctl_tx, ctl_rx) = bounded(1);
        let (wake_tx, wake_rx) = bounded(1);
        let latency = Arc::new(KeyStamps::new(true));
        let mut session = Session::new(
            WindowId::from(1),
            stream,
            inbox,
            ctl_rx,
            wake_rx,
            Arc::new(ClientDamage::new(wake_tx)),
            Instant::now(),
            Arc::clone(&latency),
            unbounded().0,
        );
        let t = TerminalId::from(4);
        let state = Arc::new(Mutex::new(TermState::new(10, 3, 0)));
        session.show(vec![Shown { id: t, state }]);
        latency.key(t, jetty_platform::monotonic_ns());
        session.push(Duration::ZERO).expect("push");
        let got = FrameReader::new(&peer).read_msg::<ServerMsg>();
        assert!(
            matches!(got, Ok(Some(ServerMsg::TermUpdate(ref u))) if u.seq == 1),
            "{got:?}"
        );
        assert_eq!(latency.answer(t, u64::MAX), None, "the push answered it");
    }

    /// Standards §2: a panic in one terminal's snapshot ends that terminal,
    /// not the session. The panicking terminal comes first in the push, and
    /// it panics after the row buffers were taken, leaving junk in them as a
    /// panic in the middle of encoding might.
    #[test]
    fn a_panicking_snapshot_skips_that_terminal_and_reports_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("s.sock");
        let listener = listen_at(&path).expect("listen");
        let peer = connect_at(&path).expect("connect");
        set_read_timeout(&peer, Some(Duration::from_secs(5))).expect("timeout");
        let stream = SharedStream::new(accept(&listener).expect("accept"));
        let (_out, inbox) = outbox(QueueBudget::default());
        let (_ctl_tx, ctl_rx) = bounded(1);
        let (wake_tx, wake_rx) = bounded(1);
        let (router_tx, router_rx) = unbounded();
        let damage = Arc::new(ClientDamage::new(wake_tx));
        let mut session = Session::new(
            WindowId::from(1),
            stream,
            inbox,
            ctl_rx,
            wake_rx,
            Arc::clone(&damage),
            Instant::now(),
            Arc::new(KeyStamps::new(false)),
            router_tx,
        );
        let (bad, good) = (TerminalId::from(1), TerminalId::from(2));
        let bad_state = Arc::new(Mutex::new(TermState::new(10, 3, 0)));
        let good_state = Arc::new(Mutex::new(TermState::new(10, 3, 0)));
        let shown = || {
            vec![
                Shown {
                    id: bad,
                    state: Arc::clone(&bad_state),
                },
                Shown {
                    id: good,
                    state: Arc::clone(&good_state),
                },
            ]
        };
        let reads = std::cell::Cell::new(0_u32);
        let mut snap = |g: MutexGuard<'_, TermState>,
                        id: TerminalId,
                        full: (&mut bool, &mut u64, bool),
                        seq: u64,
                        now: Instant,
                        s: &mut Scratch| {
            let u = snapshot(g, id, full, seq, now, s);
            if id == bad {
                reads.set(reads.get() + 1);
                s.rows.extend([7, 8, 9]);
                s.encoded.push(EncodedRow::default());
                s.row_starts.push(Pos::default());
                // A row half-built, as a panic in the middle of encoding
                // leaves it: it must not open the next terminal's first row.
                s.builder
                    .push_cell('x', &[], jetty_protocol::Style::default());
                panic!("deliberate panic in snapshot");
            }
            u
        };
        let mut reader = FrameReader::new(&peer);
        let mut next_update = || match reader.read_msg::<ServerMsg>() {
            Ok(Some(ServerMsg::TermUpdate(u))) => u,
            other => panic!("expected a TermUpdate, got {other:?}"),
        };
        let indices = |u: &TermUpdate| u.changed.iter().map(|r| r.index).collect::<Vec<_>>();

        session.show(shown());
        session.push_with(Duration::ZERO, &mut snap).expect("push");
        let u = next_update();
        assert_eq!((u.term, u.seq, u.full), (good.into(), 1, true), "{u:?}");
        assert_eq!(indices(&u), vec![0, 1, 2], "every row, nothing left over");
        assert_eq!(u.row_starts.len(), 3);
        assert!(
            u.changed
                .iter()
                .all(|r| r.runs.iter().all(|run| !run.text.contains('x'))),
            "no half-built row from the panic: {u:?}"
        );
        assert_eq!(session.seq, 1, "the push counts once");
        assert!(
            matches!(router_rx.try_recv(), Ok(RouterMsg::TermPanicked(t, _)) if t == bad),
            "the terminal is reported"
        );

        // Before the router reacts, its view still shows the terminal, and
        // both terminals are damaged again.
        session.show(shown());
        good_state
            .lock()
            .feed(b"hi", Instant::now(), &mut EventBatch::new());
        damage.mark(bad);
        damage.mark(good);
        session.collect_damage();
        session
            .push_with(Duration::from_millis(1), &mut snap)
            .expect("push");
        let u = next_update();
        assert_eq!((u.term, u.seq), (good.into(), 2), "{u:?}");
        assert_eq!(
            indices(&u),
            vec![0, 1, 2],
            "the next push carries every row"
        );
        assert_eq!(reads.get(), 1, "the terminal is not read again");
        assert!(router_rx.try_recv().is_err(), "reported once");
    }

    #[test]
    fn pending_views_coalesce_to_the_latest() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("s.sock");
        let listener = listen_at(&path).expect("listen");
        let peer = connect_at(&path).expect("connect");
        set_read_timeout(&peer, Some(Duration::from_secs(5))).expect("timeout");
        let stream = SharedStream::new(accept(&listener).expect("accept"));

        // A client that is not reading: the router keeps queueing.
        let (outbox, inbox) = outbox(QueueBudget::default());
        for i in 0..100u64 {
            let mut v = jetty_protocol::WorkspaceView::default();
            v.name = format!("v{i}");
            outbox.msg(ServerMsg::Workspace(v));
            let mut sv = jetty_protocol::SessionView::default();
            sv.id = i.into();
            outbox.msg(ServerMsg::ClosedSessions(vec![sv]));
        }
        outbox.msg(ServerMsg::Notice {
            text: "after".into(),
        });
        assert_eq!(
            inbox.rx.len(),
            2,
            "one marker for the views, plus the notice"
        );
        outbox.close(ServerMsg::WindowClosed);

        let (_ctl_tx, ctl_rx) = bounded(1);
        let (wake_tx, wake_rx) = bounded(1);
        let session = Session::new(
            WindowId::from(1),
            stream,
            inbox,
            ctl_rx,
            wake_rx,
            Arc::new(ClientDamage::new(wake_tx)),
            Instant::now(),
            Arc::new(KeyStamps::new(false)),
            unbounded().0,
        );
        let runner = std::thread::spawn(move || session.run());
        let mut reader = FrameReader::new(&peer);
        let mut got = Vec::new();
        while let Ok(Some(m)) = reader.read_msg::<ServerMsg>() {
            got.push(m);
        }
        runner.join().expect("session");
        assert_eq!(got.len(), 4, "{got:?}");
        assert!(matches!(&got[0], ServerMsg::Workspace(v) if v.name == "v99"));
        assert!(matches!(&got[1], ServerMsg::ClosedSessions(l) if l[0].id.0 == 99));
        assert!(matches!(&got[2], ServerMsg::Notice { text } if text == "after"));
        assert!(matches!(got[3], ServerMsg::WindowClosed));
    }
}
