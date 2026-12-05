//! Feedback-paced pushes: immediate echo, credit window, stretched interval,
//! and a router that stays responsive during a huge paste.

mod common;

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use common::{ClientOptions, TestServer, attach, leaves};
use jetty_protocol::{ClientMsg, MAX_PASTE, ServerMsg, TerminalId};

#[test]
fn idle_echo_is_pushed_without_waiting() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    // `cat` leaves the tty in canonical mode, so the kernel echoes our byte
    // as soon as the writer thread writes it: the measurement covers the
    // server's path (write, PTY read, parse, push), not shell scheduling.
    c.type_str(t, "cat\n");
    c.drain_quiet(Duration::from_millis(300));

    let sent = Instant::now();
    c.type_str(t, "x");
    let (at, _) = c.wait_update(t, |_| true);
    let took = at.duration_since(sent);
    // Design target: the update leaves within ~10 ms of the PTY output (no
    // timer wait when the terminal was idle). 50 ms leaves room for
    // scheduling on a loaded machine; a fixed 16 ms tick would still pass,
    // but a missed wake-up (waiting for the next event) would not.
    assert!(took < Duration::from_millis(50), "echo took {took:?}");
}

#[test]
fn unacked_client_gets_at_most_two_updates() {
    let server = TestServer::start();
    let mut c = server.connect_with(ClientOptions {
        auto_ack: false,
        ..ClientOptions::default()
    });
    let ws = c.wait_workspace(|w| !w.tabs.is_empty());
    let t = leaves(&ws.tabs[0])[0];
    c.type_str(t, "yes\n");

    // Observe a flood without acknowledging anything.
    let mut seqs = BTreeSet::new();
    let window = Instant::now() + Duration::from_secs(1);
    while let Some(r) = c.next(window.saturating_duration_since(Instant::now())) {
        if let ServerMsg::TermUpdate(u) = r.msg {
            seqs.insert(u.seq);
        }
    }
    assert!(!seqs.is_empty(), "no update at all");
    assert!(
        seqs.len() <= 2,
        "{} unacknowledged updates: {seqs:?}",
        seqs.len()
    );

    // Acknowledging reopens the window.
    let last = *seqs.iter().next_back().expect("a seq");
    c.set_acking(true);
    for seq in &seqs {
        c.send(&ClientMsg::FrameDone {
            seq: *seq,
            draw_ms: 1.0,
        });
    }
    c.wait_update(t, |u| u.seq > last);
}

#[test]
fn slow_client_stretches_interval() {
    let server = TestServer::start();
    let mut c = server.connect_with(ClientOptions {
        draw_ms: 50.0,
        ..ClientOptions::default()
    });
    let ws = c.wait_workspace(|w| !w.tabs.is_empty());
    let t = leaves(&ws.tabs[0])[0];
    c.type_str(t, "yes\n");

    // Ten frames acknowledged with draw_ms = 50 put the EMA (alpha 0.2) at
    // 50 * (1 - 0.8^10) = 44.6 ms, above the 16.7 ms of 60 Hz.
    for _ in 0..12 {
        c.wait_update(t, |_| true);
    }
    let mut times = Vec::new();
    for _ in 0..11 {
        times.push(c.wait_update(t, |_| true).0);
    }
    // The mean over ten gaps absorbs delivery jitter of single updates.
    let span = times[10].duration_since(times[0]);
    let mean = span / 10;
    assert!(
        mean >= Duration::from_millis(40),
        "mean gap {mean:?} under flood"
    );
}

#[test]
fn large_paste_does_not_block_router() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    // A program that floods output and never reads its input.
    c.type_str(t, "stty raw; yes\n");
    c.wait_until("yes flooding", |c| {
        c.screen_rows(t).iter().filter(|r| r.contains('y')).count() >= 5
    });

    c.send(&ClientMsg::Paste {
        term: TerminalId::from(t),
        text: "a".repeat(MAX_PASTE),
    });
    let sent = Instant::now();
    c.send(&ClientMsg::NewTab { cwd_from: None });
    c.wait_workspace(|w| w.tabs.len() == 2);
    let took = sent.elapsed();
    assert!(
        took < Duration::from_secs(1),
        "NewTab applied after {took:?}"
    );
}
