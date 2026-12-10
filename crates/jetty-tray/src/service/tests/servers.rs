//! A show's answer is tracked by the server that gave it (`service/servers.rs`), whatever the timing of the
//! server change that names that server.

use super::*;

/// A view in which `t1` and `t2` have `s1` and `s2`, and `t3` is working (a terminal that notifies nobody, so a
/// test can change a view without a notification).
fn three(s1: StatusView, s2: StatusView, s3: StatusView) -> OverviewView {
    one(vec![term(1, s1), term(2, s2), term(3, s3)])
}

/// Shows for `t1` (id 1) and then `t2` (id 2) reach the server `to`, whose takeover is not reported; returns once
/// the loop has taken t1's answer (it takes the worker's answers before the view that follows them).
fn two_shows_reach(h: &Harness, to: &str) {
    use StatusView::{Idle, NeedsYou};
    let idle = three(Idle, Idle, Idle);
    h.view(idle.clone());
    h.taken(&idle, false);
    h.reach(to);
    let v = three(NeedsYou, Idle, Idle);
    h.view(v.clone());
    h.taken(&v, false);
    assert_eq!(notified(&h.next_note()).summary, "t1");
    let w = three(NeedsYou, NeedsYou, Idle);
    h.view(w.clone());
    h.taken(&w, false);
    // The worker sent t1's answer before it made this call.
    assert_eq!(notified(&h.next_note()).summary, "t2");
    let x = three(NeedsYou, NeedsYou, StatusView::Working);
    h.view(x.clone());
    h.taken(&x, false);
}

#[test]
fn a_show_the_new_server_answered_before_its_takeover_was_reported_is_tracked() {
    let h = start(Options {
        caps: Some(false),
        ..Options::default()
    });
    two_shows_reach(&h, ":1.2");
    h.broadcast(&changed(Some(":1.2")));
    // Its click reveals, and looking at the terminal closes it at the server that gave it.
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("new".into()),
    });
    assert_eq!(
        h.next_out(),
        ClientMsg::Reveal {
            term: tid(1),
            activation_token: Some("new".into()),
        }
    );
    let mut seen = term(1, StatusView::NeedsYou);
    seen.looking = true;
    h.view(one(vec![
        seen,
        term(2, StatusView::NeedsYou),
        term(3, StatusView::Working),
    ]));
    assert_eq!(h.next_note(), NoteCall::Close(1, ":1.2".into()));
}

#[test]
fn a_waiting_show_outlasts_the_old_server_leaving_and_is_tracked_when_the_new_one_takes_over() {
    // The old server exits before the new one takes the name (two changes), and the answer came first.
    let h = start(Options {
        caps: Some(false),
        ..Options::default()
    });
    two_shows_reach(&h, ":1.2");
    h.broadcast(&changed(None));
    h.broadcast(&changed(Some(":1.2")));
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("new".into()),
    });
    assert_eq!(
        h.next_out(),
        ClientMsg::Reveal {
            term: tid(1),
            activation_token: Some("new".into()),
        }
    );
}

#[test]
fn a_show_waiting_at_exit_is_closed_at_its_server_within_the_budget() {
    let (close_tx, close_gate) = unbounded();
    let mut h = start(Options {
        caps: Some(false),
        close_gate: Some(close_gate),
        exit_wait: Some(Duration::from_millis(100)),
        ..Options::default()
    });
    two_shows_reach(&h, ":1.2");
    // The helper ends before the takeover is reported: both shows are closed at the server that gave them,
    // and the first close hangs: the exit waits its whole budget, and no longer.
    let sent = Instant::now();
    h.server = None;
    assert_eq!(h.ended(), Ended::ServerGone);
    assert!(
        sent.elapsed() >= Duration::from_millis(100),
        "returned without waiting for the closes"
    );
    // t2's answer may have reached the worker after its retirement: then the worker closed it itself, first.
    let mut closes = Vec::new();
    for _ in 0..2 {
        closes.push(h.next_note());
        close_tx.send(()).unwrap();
    }
    closes.sort_by_key(|c| format!("{c:?}"));
    assert_eq!(
        closes,
        [
            NoteCall::Close(1, ":1.2".into()),
            NoteCall::Close(2, ":1.2".into())
        ]
    );
}

#[test]
fn a_retired_workers_late_answer_is_closed_at_the_server_that_gave_it() {
    let (gate_tx, gate) = unbounded();
    let h = start(Options {
        gate: Some(gate),
        ..Options::default()
    });
    let first = one(vec![term(1, StatusView::Idle)]);
    h.view(first.clone());
    h.taken(&first, false);
    // The show reaches a new server whose takeover the loop never hears of, and hangs there.
    h.reach(":1.2");
    let v = one(vec![term(1, StatusView::NeedsYou)]);
    h.view(v.clone());
    assert_eq!(notified(&h.next_note()).summary, "t1");
    // Switched off (applied before the next view): the worker is retired with the show still out.
    h.enabled.send((false, true)).unwrap();
    let idle = one(vec![term(1, StatusView::Idle)]);
    h.view(idle.clone());
    h.taken(&idle, false);
    // The worker closes the late answer at `:1.2`, never at the server the client started with.
    gate_tx.send(()).unwrap();
    assert_eq!(h.next_note(), NoteCall::Close(1, ":1.2".into()));
}

#[test]
fn a_stale_answer_is_settled_so_the_terminals_next_show_is_tracked() {
    let (gate_tx, gate) = unbounded();
    let h = start(Options {
        caps: Some(false),
        gate: Some(gate),
        rendezvous: true,
        ..Options::default()
    });
    prime_then(&h, StatusView::NeedsYou);
    // The show reached the first server; the server is replaced, then the old one answers (id 1): stale. The loop
    // took the change when `replace_server` returned, and has handled it once it has taken a view sent after it
    // (a terminal appears), so the answer comes after the change.
    assert_eq!(notified(&h.next_note()).summary, "t1");
    h.replace_server(":1.2");
    let w = one(vec![
        term(1, StatusView::NeedsYou),
        term(2, StatusView::Idle),
    ]);
    h.view(w.clone());
    h.taken(&w, false);
    gate_tx.send(()).unwrap();
    // Looked at, then a new event. Had the stale show stayed in flight, the look would doom the next show (closed
    // on arrival, never tracked).
    let mut seen = term(1, StatusView::Failed);
    seen.looking = true;
    let seen = one(vec![seen, term(2, StatusView::Idle)]);
    h.view(seen.clone());
    h.taken(&seen, false);
    h.view(one(vec![
        term(1, StatusView::NeedsYou),
        term(2, StatusView::Idle),
    ]));
    assert_eq!(notified(&h.next_note()).summary, "t1"); // id 2, from `:1.2`
    gate_tx.send(()).unwrap();
    h.broadcast(&NotificationEvent::Clicked {
        id: 2,
        token: Some("new".into()),
    });
    assert_eq!(
        h.next_out(),
        ClientMsg::Reveal {
            term: tid(1),
            activation_token: Some("new".into()),
        }
    );
    assert!(h.note_calls.try_recv().is_err(), "nothing was closed");
}
