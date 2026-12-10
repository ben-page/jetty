use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use jetty_core::WindowId;
use jetty_platform::{Stream, accept, connect_at, listen_at, set_read_timeout};
use jetty_protocol::{FrameReader, Pos, SearchOutcome, SearchQuery, ServerMsg};
use jetty_term::EventBatch;
use parking_lot::Mutex;

use super::*;
use crate::client::{Control, Outbox, Outgoing, QueueBudget, outbox};
use crate::damage::ClientDamage;
use crate::latency::KeyStamps;
use crate::query::Ask;
use crate::router::RouterMsg;

/// A session on one end of a socket: its outbox, the other end, and the
/// router's inbox it reports to.
struct Fixture {
    session: Session,
    out: Outbox,
    peer: FrameReader<Stream>,
    router: Receiver<RouterMsg>,
    _ctl: Sender<Control>,
    _dir: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("s.sock");
    let listener = listen_at(&path).expect("listen");
    let peer = connect_at(&path).expect("connect");
    set_read_timeout(&peer, Some(Duration::from_secs(5))).expect("timeout");
    let stream = SharedStream::new(accept(&listener).expect("accept"));
    let (out, inbox) = outbox(QueueBudget::default());
    let (ctl_tx, ctl_rx) = bounded(1);
    let (wake_tx, wake_rx) = bounded(1);
    let (router_tx, router) = unbounded();
    let session = Session::new(
        WindowId::from(1),
        stream,
        inbox,
        ctl_rx,
        wake_rx,
        Arc::new(ClientDamage::new(wake_tx)),
        Instant::now(),
        Arc::new(KeyStamps::new(false)),
        router_tx,
    );
    Fixture {
        session,
        out,
        peer: FrameReader::new(peer),
        router,
        _ctl: ctl_tx,
        _dir: dir,
    }
}

impl Fixture {
    /// Hands `q` over as the router does, and has the session take it in.
    fn hand_over(&mut self, q: Query) {
        assert!(self.out.query(q));
        let Ok(Outgoing::Query(q)) = self.session.out.rx.try_recv() else {
            panic!("a query queued");
        };
        let s = &mut self.session;
        s.queries
            .arrive(*q, &mut s.stream, &s.out.latest)
            .expect("taken in");
    }

    fn read(&mut self) -> ServerMsg {
        match self.peer.read_msg::<ServerMsg>() {
            Ok(Some(m)) => m,
            other => panic!("expected a message, got {other:?}"),
        }
    }

    fn queued(&self) -> usize {
        self.session.out.latest.queued_msgs()
    }
}

fn terminal(text: &[u8]) -> Arc<Mutex<TermState>> {
    let state = Arc::new(Mutex::new(TermState::new(10, 3, 0)));
    state
        .lock()
        .feed(text, Instant::now(), &mut EventBatch::new());
    state
}

fn whole(state: &Mutex<TermState>) -> Ask {
    Ask::Text {
        range: crate::query::tests::whole_range(&state.lock()),
        block: false,
    }
}

/// A search for `x`, back from the bottom of a terminal made by [`terminal`].
fn search(request: u32) -> Ask {
    Ask::Search {
        request,
        query: SearchQuery::new(
            "x".to_owned(),
            Pos::new(jetty_protocol::ScreenView::Primary, 2, 9),
        ),
    }
}

/// Standards §2: a panic in a query step answers that query empty and
/// stops the session reading the terminal, not the session.
#[test]
fn a_panicking_query_step_answers_empty_and_reports_it() {
    let mut f = fixture();
    let (bad, good) = (TerminalId::from(1), TerminalId::from(2));
    let (bad_state, good_state) = (terminal(b"oops"), terminal(b"fine"));
    f.hand_over(Query::new(
        bad,
        Some(Arc::clone(&bad_state)),
        whole(&bad_state),
        100,
    ));
    f.hand_over(Query::new(
        bad,
        Some(Arc::clone(&bad_state)),
        whole(&bad_state),
        100,
    ));
    f.hand_over(Query::new(
        good,
        Some(Arc::clone(&good_state)),
        whole(&good_state),
        100,
    ));
    assert_eq!(f.queued(), 3, "counted from the hand-over");

    let steps = std::cell::Cell::new(0);
    let mut step = |q: &mut Query, s: &TermState| {
        steps.set(steps.get() + 1);
        assert!(q.term() != bad, "deliberate panic in a query step");
        q.step(s)
    };
    f.session.query_step_with(&mut step).expect("step");
    assert_eq!(
        f.read(),
        ServerMsg::SelectedText {
            text: String::new()
        }
    );
    assert!(
        matches!(f.router.try_recv(), Ok(RouterMsg::TermPanicked(t, "query")) if t == bad),
        "the terminal is reported"
    );
    // The next query of that terminal is answered empty without a step.
    f.session.query_step_with(&mut step).expect("step");
    assert_eq!(
        f.read(),
        ServerMsg::SelectedText {
            text: String::new()
        }
    );
    assert_eq!(steps.get(), 1, "the terminal is not read again");
    assert!(f.router.try_recv().is_err(), "reported once");
    // Another terminal's query is still answered.
    f.session.query_step_with(&mut step).expect("step");
    let ServerMsg::SelectedText { text } = f.read() else {
        panic!("a selection");
    };
    assert!(text.starts_with("fine"), "{text:?}");
    assert!(f.session.queries.is_empty());
    assert_eq!(f.queued(), 0, "uncounted once answered");
}

#[test]
fn a_superseded_search_is_answered_at_once() {
    let mut f = fixture();
    let (t, other) = (TerminalId::from(1), TerminalId::from(2));
    let state = terminal(b"x");
    f.hand_over(Query::new(t, Some(Arc::clone(&state)), search(1), 100));
    f.hand_over(Query::new(other, Some(Arc::clone(&state)), search(2), 100));
    f.hand_over(Query::new(t, Some(Arc::clone(&state)), search(3), 100));
    // Written while taking the newer one in, before any step.
    assert_eq!(
        f.read(),
        ServerMsg::SearchResult {
            term: t.into(),
            request: 1,
            outcome: SearchOutcome::Gone,
        }
    );
    assert_eq!(f.queued(), 2);
    for request in [2, 3] {
        f.session.query_step_with(&mut Query::step).expect("step");
        assert!(
            matches!(
                f.read(),
                ServerMsg::SearchResult { request: r, outcome: SearchOutcome::Found(_), .. } if r == request
            ),
            "{request}"
        );
    }
    assert_eq!(f.queued(), 0);
}

#[test]
fn a_selection_over_the_limit_is_answered_empty_with_a_notice() {
    let mut f = fixture();
    let state = terminal(b"0123456789abcdef");
    f.hand_over(Query::new(
        TerminalId::from(1),
        Some(Arc::clone(&state)),
        whole(&state),
        4,
    ));
    f.session.query_step_with(&mut Query::step).expect("step");
    assert_eq!(
        f.read(),
        ServerMsg::SelectedText {
            text: String::new()
        }
    );
    assert!(matches!(f.read(), ServerMsg::Notice { text } if text.contains("not copied")));
    assert_eq!(f.queued(), 0);
}

/// A query whose terminal is locked does not hold up the router's other
/// messages, and one superseded while it waits is not stepped.
#[test]
fn a_query_superseded_while_waiting_for_its_lock_gives_up_the_wait() {
    let mut f = fixture();
    let t = TerminalId::from(1);
    let state = terminal(b"x");
    f.hand_over(Query::new(t, Some(Arc::clone(&state)), search(1), 100));
    // Stands in for a PTY reader holding the lock through a long batch.
    let guard = state.lock();
    // Queued while the session waits: a notice, then a newer search.
    assert!(f.out.msg(ServerMsg::Notice { text: "hi".into() }));
    assert!(
        f.out
            .query(Query::new(t, Some(Arc::clone(&state)), search(2), 100))
    );
    let gave_up = std::thread::scope(|s| {
        let (done_tx, done) = bounded(1);
        let session = &mut f.session;
        let stepper = s.spawn(move || {
            let stepped = session.query_step_with(&mut Query::step);
            let _ = done_tx.send(());
            stepped
        });
        // Released before asserting, so a regression fails, not hangs.
        let gave_up = done.recv_timeout(Duration::from_secs(10)).is_ok();
        drop(guard);
        stepper.join().expect("stepper").expect("step");
        gave_up
    });
    assert!(gave_up, "the wait went on with the lock held");
    assert_eq!(f.read(), ServerMsg::Notice { text: "hi".into() });
    assert!(matches!(
        f.read(),
        ServerMsg::SearchResult {
            request: 1,
            outcome: SearchOutcome::Gone,
            ..
        }
    ));
    f.session.query_step_with(&mut Query::step).expect("step");
    assert!(matches!(
        f.read(),
        ServerMsg::SearchResult {
            request: 2,
            outcome: SearchOutcome::Found(_),
            ..
        }
    ));
    assert_eq!(f.queued(), 0);
}

/// A long unlocked query takes one chunk per turn, and every message ready
/// at a turn's look is written before that turn's chunk (not one message per
/// chunk), so the window's own updates do not wait on its query.
#[test]
fn every_ready_message_is_written_before_the_next_chunk() {
    const MESSAGES: usize = 3;
    let mut f = fixture();
    let t = TerminalId::from(1);
    let state = Arc::new(Mutex::new(TermState::new(20, 5, 1000)));
    for n in 0..2000 {
        state.lock().feed(
            format!("line {n}\r\n").as_bytes(),
            Instant::now(),
            &mut EventBatch::new(),
        );
    }
    assert!(f.out.query(Query::new(
        t,
        Some(Arc::clone(&state)),
        whole(&state),
        usize::MAX
    )));
    for n in 0..MESSAGES {
        assert!(f.out.msg(ServerMsg::Notice {
            text: n.to_string()
        }));
    }
    let steps = std::cell::Cell::new(0);
    let mut step = |q: &mut Query, s: &TermState| {
        steps.set(steps.get() + 1);
        q.step(s)
    };
    // The first turn: the query is taken in (it was queued first), then the
    // messages behind it are all written, then one chunk.
    assert!(f.session.turn_with(&mut step).expect("turn"));
    assert_eq!(steps.get(), 1, "one chunk in the turn");
    assert!(!f.session.queries.is_empty(), "the query needs more chunks");
    assert_eq!(f.queued(), 1, "only the unanswered query is still counted");
    let mut turns = 1;
    while !f.session.queries.is_empty() {
        assert!(f.session.turn_with(&mut step).expect("turn"));
        turns += 1;
        assert!(turns < 100, "the query never finished");
    }
    assert!(steps.get() >= 2, "several chunks: {}", steps.get());
    for n in 0..MESSAGES {
        assert_eq!(
            f.read(),
            ServerMsg::Notice {
                text: n.to_string()
            },
            "in arrival order"
        );
    }
    assert!(matches!(f.read(), ServerMsg::SelectedText { .. }));
    assert_eq!(f.queued(), 0);
}

/// A window that lets go while a query runs, with nothing queued, ends the
/// session at the next turn: its disconnect is looked at even though no
/// message is ready.
#[test]
fn a_window_that_lets_go_while_a_query_runs_ends_the_session() {
    let mut f = fixture();
    let t = TerminalId::from(1);
    let state = Arc::new(Mutex::new(TermState::new(20, 5, 1000)));
    for n in 0..2000 {
        state.lock().feed(
            format!("line {n}\r\n").as_bytes(),
            Instant::now(),
            &mut EventBatch::new(),
        );
    }
    f.hand_over(Query::new(
        t,
        Some(Arc::clone(&state)),
        whole(&state),
        usize::MAX,
    ));
    // The query's first chunk leaves it unfinished, so the session keeps turning.
    assert!(f.session.turn_with(&mut Query::step).expect("turn"));
    assert!(!f.session.queries.is_empty(), "the query needs more chunks");
    drop(f.out);
    assert!(!f.session.turn_with(&mut Query::step).expect("turn"));
}
