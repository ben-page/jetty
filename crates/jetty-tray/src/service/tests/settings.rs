//! The settings notice: a reload of `config.toml` with errors while no window shows a workspace is a desktop
//! notification (`settings_notice.rs` decides; the loop shows, closes and follows clicks).

use super::*;
use crate::fixtures::{view, ws};

/// A view whose one workspace, with `t<n>` working (a terminal that notifies nobody), is in no window. Returns once
/// the service has taken it.
fn windowless(h: &Harness, n: u64) -> OverviewView {
    let v = view(vec![ws(1, "w", None, vec![term(n, StatusView::Working)])]);
    h.view(v.clone());
    h.taken(&v, false);
    v
}

/// The settings notice for one error, `body`.
fn notice(body: &str) -> NoteCall {
    NoteCall::Notify(Notification {
        summary: "config.toml has an error".into(),
        body: body.into(),
        urgency: 1,
        expiry: crate::model::Expiry::ServiceDefault,
    })
}

/// The server is asked to show the Overview with `token`, as a click on the tray icon asks.
fn overview_asked(h: &Harness, token: Option<&str>) {
    assert_eq!(
        h.next_out(),
        ClientMsg::ShowOverview {
            activation_token: token.map(str::to_owned),
            request: OverviewRequest::Show,
        }
    );
}

/// A program's notification for `t1`; returns once the worker makes its call, so its answer to every earlier
/// show is in the loop's queue (it is taken before the next event).
fn settled(h: &Harness) {
    h.send(program_note(1, "sync"));
    assert_eq!(notified(&h.next_note()).summary, "t1");
}

#[test]
fn a_settings_error_with_no_window_is_notified() {
    let h = start(Options::default());
    windowless(&h, 1);
    h.reload(&["e1"]);
    assert_eq!(h.next_note(), notice("e1"));
}

#[test]
fn a_settings_error_with_a_window_open_is_not_notified() {
    let h = start(Options::default());
    let open = one(vec![term(1, StatusView::Working)]);
    h.view(open.clone());
    h.taken(&open, false);
    h.reload(&["e1"]);
    // The window goes: the errors it showed are not announced.
    windowless(&h, 2);
    h.reload(&["e1"]);
    h.reload(&["e2"]);
    assert_eq!(h.next_note(), notice("e2"), "the first call");
}

#[test]
fn the_same_errors_are_not_notified_twice() {
    let h = start(Options::default());
    windowless(&h, 1);
    h.reload(&["e1"]);
    h.reload(&["e1"]);
    assert_eq!(h.next_note(), notice("e1"));
    settled(&h);
}

#[test]
fn a_moved_error_is_not_announced_again() {
    let h = start(Options::default());
    windowless(&h, 1);
    let at = |line: usize| {
        vec![SettingsError::of(
            Some("font"),
            "too big",
            &format!("{line}:11: too big"),
        )]
    };
    h.reload_errors(at(2));
    assert_eq!(h.next_note(), notice("2:11: too big"));
    // Saved again with a line added above it: no second notice.
    h.reload_errors(at(3));
    settled(&h);
}

#[test]
fn a_clean_reload_closes_the_settings_notice() {
    let h = start(Options::default());
    windowless(&h, 1);
    h.reload(&["e1"]);
    assert_eq!(h.next_note(), notice("e1"));
    settled(&h); // id 1 is on screen
    h.reload(&[]);
    assert_eq!(h.next_note(), closed(1));
}

#[test]
fn a_clean_reload_with_a_window_open_closes_the_settings_notice() {
    let h = start(Options::default());
    windowless(&h, 1);
    h.reload(&["e1"]);
    assert_eq!(h.next_note(), notice("e1"));
    settled(&h); // id 1 is on screen
    // A window opens (the user clicked the notice), then the file is fixed.
    let open = one(vec![
        term(1, StatusView::Working),
        term(2, StatusView::Working),
    ]);
    h.view(open.clone());
    h.taken(&open, false);
    h.reload(&[]);
    assert_eq!(h.next_note(), closed(1));
}

#[test]
fn a_reload_before_the_first_overview_waits_for_it() {
    let h = start(Options::default());
    // No Overview yet: held, and decided when it comes. A window open then shows the errors.
    h.reload(&["e1"]);
    let open = one(vec![term(1, StatusView::Working)]);
    h.view(open.clone());
    h.taken(&open, false);
    windowless(&h, 2);
    h.reload(&["e1"]);
    h.reload(&["e2"]);
    assert_eq!(h.next_note(), notice("e2"), "the first call");
}

#[test]
fn start_errors_with_a_window_at_the_first_overview_are_not_notified() {
    let h = start(Options {
        settings_errors: vec![SettingsError::of(None, "e1", "e1")],
        ..Options::default()
    });
    let open = one(vec![term(1, StatusView::Working)]);
    h.view(open.clone());
    h.taken(&open, false);
    windowless(&h, 1);
    h.reload(&["e1"]);
    settled(&h);
}

#[test]
fn start_errors_with_no_window_at_the_first_overview_are_announced() {
    // A helper restarted (after a crash, a lost bus, or the setting turned back on) with no window open.
    let h = start(Options {
        settings_errors: vec![SettingsError::of(None, "e0", "e0")],
        ..Options::default()
    });
    // The latest set before the first Overview is the one decided.
    h.reload(&["e1"]);
    windowless(&h, 1);
    assert_eq!(h.next_note(), notice("e1"));
    h.reload(&["e1"]);
    settled(&h);
}

#[test]
fn a_window_opening_with_new_errors_closes_the_settings_notice() {
    let h = start(Options::default());
    windowless(&h, 1);
    h.reload(&["e1"]);
    assert_eq!(h.next_note(), notice("e1"));
    settled(&h); // id 1 is on screen
    let open = one(vec![
        term(1, StatusView::Working),
        term(2, StatusView::Working),
    ]);
    h.view(open.clone());
    h.taken(&open, false);
    // The window shows the new errors: the popup goes.
    h.reload(&["e2"]);
    assert_eq!(h.next_note(), closed(1));
}

#[test]
fn a_pause_holds_back_the_settings_notice() {
    let h = start(Options::default());
    let v = view(vec![ws(
        1,
        "w",
        None,
        vec![term(1, StatusView::Working), term(2, StatusView::Working)],
    )]);
    h.view(v.clone());
    h.taken(&v, false);
    h.reload(&["e1"]);
    assert_eq!(h.next_note(), notice("e1"));
    settled(&h); // id 1 is on screen
    h.menu(&v, false, &TrayAction::PauseHour, None);
    h.taken(&v, true);
    // Paused: a clean reload still withdraws, and a new set shows nothing.
    h.reload(&[]);
    assert_eq!(h.next_note(), closed(1));
    h.reload(&["e2"]);
    h.menu(&v, true, &TrayAction::Resume, None);
    h.taken(&v, false);
    h.send(program_note(2, "sync"));
    assert_eq!(notified(&h.next_note()).summary, "t2", "nothing before it");
    // After the pause, the next reload decides again: `e2` was not recorded as seen.
    h.reload(&["e2"]);
    assert_eq!(h.next_note(), notice("e2"));
}

#[test]
fn clicking_the_settings_notice_opens_the_overview() {
    let h = start(Options::default());
    windowless(&h, 1);
    h.reload(&["e1"]);
    assert_eq!(h.next_note(), notice("e1"));
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("tok".into()),
    });
    overview_asked(&h, Some("tok"));
    // With no Overview window to raise, the server asks for one, and it opens with the click's token.
    h.send(ServerMsg::OpenOverview {
        request: OverviewRequest::Show,
    });
    assert_eq!(
        h.next_launch(),
        (Launch::Overview(OverviewRequest::Show), Some("tok".into()))
    );
    assert!(h.out.try_recv().is_err(), "no terminal is revealed");
}

#[test]
fn an_invalid_token_on_the_settings_notice_never_reaches_a_window() {
    let h = start(Options::default());
    windowless(&h, 1);
    h.reload(&["e1"]);
    assert_eq!(h.next_note(), notice("e1"));
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("bad\ntoken".into()),
    });
    overview_asked(&h, None);
}

#[test]
fn an_early_click_on_the_settings_notice_opens_the_overview() {
    let (gate_tx, gate) = unbounded();
    let h = start(Options {
        gate: Some(gate),
        ..Options::default()
    });
    windowless(&h, 1);
    h.reload(&["e1"]);
    // Held inside `notify`: its id is not back yet when the click comes.
    assert_eq!(h.next_note(), notice("e1"));
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("early".into()),
    });
    gate_tx.send(()).unwrap();
    overview_asked(&h, Some("early"));
}

#[test]
fn no_notification_client_means_no_settings_notice() {
    let h = start(Options {
        notifier: false,
        ..Options::default()
    });
    windowless(&h, 1);
    h.reload(&["e1"]);
    h.reload(&[]);
    h.reload(&["e1"]);
    // The shows decided without a client were never made: the next client shows the errors, as its first call.
    h.enabled.send((true, true)).unwrap();
    h.reload(&["e1"]);
    assert_eq!(h.next_note(), notice("e1"));
}

#[test]
fn a_new_notification_client_forgets_the_settings_notice() {
    let h = start(Options::default());
    windowless(&h, 1);
    h.reload(&["e1"]);
    assert_eq!(h.next_note(), notice("e1"));
    // Switched off: the notice is closed with the client.
    h.enabled.send((false, true)).unwrap();
    assert_eq!(h.next_note(), closed(1));
    h.enabled.send((true, true)).unwrap();
    // A clean reload closes nothing at the new client, and its notice (its own id 1) is tracked.
    h.reload(&[]);
    h.reload(&["e2"]);
    assert_eq!(h.next_note(), notice("e2"), "no close before it");
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("new".into()),
    });
    overview_asked(&h, Some("new"));
}

#[test]
fn a_settings_show_in_flight_at_switch_off_does_not_hold_up_the_next_client() {
    let (gate_tx, gate) = unbounded();
    let h = start(Options {
        gate: Some(gate),
        ..Options::default()
    });
    windowless(&h, 1);
    h.reload(&["e1"]);
    assert_eq!(h.next_note(), notice("e1")); // held inside `notify`: never answered to the loop
    h.enabled.send((false, true)).unwrap();
    windowless(&h, 2); // the loop has taken the switch-off once it has taken this view
    h.enabled.send((true, true)).unwrap();
    h.reload(&[]);
    h.reload(&["e2"]);
    assert_eq!(h.next_note(), notice("e2"));
    // The new client's id 1 is the notice's, not the old show's.
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("new".into()),
    });
    overview_asked(&h, Some("new"));
    drop(gate_tx);
}

#[test]
fn a_replaced_notification_server_forgets_the_settings_notice() {
    let mut h = start(Options {
        caps: Some(false),
        rendezvous: true,
        ..Options::default()
    });
    h.cap_calls.recv_timeout(WAIT).unwrap(); // the read at start
    windowless(&h, 1);
    h.reload(&["e1"]);
    assert_eq!(h.next_note(), notice("e1"));
    settled(&h); // the notice is id 1, t1's id 2
    // The server is replaced; the service has handled it once it asks for the capabilities again.
    h.replace_server(":1.2");
    h.cap_calls.recv_timeout(WAIT).unwrap();
    // The old server's id 1 opens nothing, and a clean reload closes nothing.
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("old".into()),
    });
    h.reload(&[]);
    h.reload(&["e2"]);
    assert_eq!(h.next_note(), notice("e2"), "no close before it");
    assert!(h.out.try_recv().is_err(), "the old id opened nothing");
    // At the end, the old server's notifications are closed there, and the new notice at the new server.
    h.server = None;
    assert_eq!(h.ended(), Ended::ServerGone);
    let mut closes: Vec<_> = h.note_calls.try_iter().collect();
    closes.sort_by_key(|c| format!("{c:?}"));
    assert_eq!(
        closes,
        [closed(1), closed(2), NoteCall::Close(3, ":1.2".into())]
    );
}
