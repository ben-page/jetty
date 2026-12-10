//! Notifications against a fake notification server on the in-process bus.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use crossbeam_channel::{Receiver, RecvTimeoutError, unbounded};

use super::*;
use crate::testing::{FakeBus, FakePeer};
use crate::token::ManualClock;
use crate::{AppIdentity, Reply, RequestNameReply, release_name, request_name};

const WAIT: Duration = Duration::from_secs(5);

/// A notification server owning `org.freedesktop.Notifications`: it forwards every call to the returned channel,
/// answers `Notify` with ids 1, 2, …, and `GetCapabilities` with `actions`, `body`, `body-markup`.
fn fake_server(bus: &FakeBus) -> (FakePeer, Receiver<Message>) {
    let peer = bus.peer(NAME);
    let (tx, rx) = unbounded();
    let next = AtomicU32::new(1);
    peer.handle(PATH, move |m: &Message| {
        tx.send(m.clone()).unwrap();
        match m.member.as_deref() {
            Some("Notify") => Reply::Ok(
                Signature::fixed("u"),
                vec![Value::U32(next.fetch_add(1, Ordering::Relaxed))],
            ),
            Some("CloseNotification") => Reply::empty(),
            Some("GetCapabilities") => Reply::Ok(
                Signature::fixed("as"),
                vec![strings(&["actions", "body", "body-markup"])],
            ),
            _ => Reply::unknown_method(m),
        }
    });
    (peer, rx)
}

/// The unique bus name of `peer`.
fn unique(peer: &FakePeer) -> String {
    peer.connection().unique_name().to_owned()
}

fn emit(peer: &FakePeer, member: &str, sig: &str, body: Vec<Value>) {
    peer.emit(PATH, NAME, member, sig, body).unwrap();
}

fn token(peer: &FakePeer, id: u32, token: &str) {
    emit(
        peer,
        "ActivationToken",
        "us",
        vec![Value::U32(id), Value::Str(token.into())],
    );
}

fn action(peer: &FakePeer, id: u32, key: &str) {
    emit(
        peer,
        "ActionInvoked",
        "us",
        vec![Value::U32(id), Value::Str(key.into())],
    );
}

fn closed(peer: &FakePeer, id: u32) {
    emit(
        peer,
        "NotificationClosed",
        "uu",
        vec![Value::U32(id), Value::U32(2)],
    );
}

fn clicked(id: u32, token: Option<&str>) -> NotificationEvent {
    NotificationEvent::Clicked {
        id,
        token: token.map(str::to_owned),
    }
}

/// An application's identity whose every string differs from Jetty's: nothing of Jetty's is built in.
fn identity() -> AppIdentity {
    AppIdentity {
        name: "Example App".into(),
        notification_icon: "org.example.app".into(),
        desktop_entry: "org.example.App".into(),
        item_id: "example-app".into(),
        item_title: "Example App".into(),
        click_label: "Open".into(),
    }
}

/// A channel for the client's events that nobody reads.
fn no_events() -> crossbeam_channel::Sender<NotificationEvent> {
    unbounded().0
}

fn note(summary: &str, body: &str, urgency: u8) -> Notification {
    Notification {
        summary: summary.into(),
        body: body.into(),
        urgency,
        expiry: Expiry::ServerDefault,
    }
}

#[test]
fn a_notification_that_never_expires_sends_timeout_zero() {
    let bus = FakeBus::new();
    let (_server, calls) = fake_server(&bus);
    let c = bus.connect();
    let n = Notifications::new(&c, &identity(), unbounded::<NotificationEvent>().0).unwrap();
    let mut never = note("s", "b", 1);
    never.expiry = Expiry::Never;
    n.notify(&never).unwrap();
    let m = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(m.body.get(7), Some(&Value::I32(0)), "{:?}", m.body);
}

#[test]
fn notify_sends_the_fields_and_returns_the_id_and_the_server() {
    let bus = FakeBus::new();
    let (server, calls) = fake_server(&bus);
    let c = bus.connect();
    let (tx, _events) = unbounded::<NotificationEvent>();
    let n = Notifications::new(&c, &identity(), tx).unwrap();
    // The text goes as given: escaping is the caller's choice (it knows the server's capabilities).
    let shown = n.notify(&note("Build", "a <b> & c", 2)).unwrap();
    assert_eq!(
        shown,
        Shown {
            id: 1,
            server: unique(&server),
        },
        "the id, and the unique name of the server that answered"
    );
    let m = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(m.member.as_deref(), Some("Notify"));
    assert_eq!(m.interface.as_deref(), Some(NAME));
    assert_eq!(m.signature.as_str(), "susssasa{sv}i");
    assert_eq!(
        m.body,
        vec![
            Value::Str("Example App".into()),
            Value::U32(0),
            Value::Str("org.example.app".into()),
            Value::Str("Build".into()),
            Value::Str("a <b> & c".into()),
            strings(&["default", "Open"]),
            Value::Dict(
                Signature::fixed("s"),
                Signature::fixed("v"),
                vec![
                    (
                        Value::Str("desktop-entry".into()),
                        Value::Variant(Box::new(Value::Str("org.example.App".into())))
                    ),
                    (
                        Value::Str("urgency".into()),
                        Value::Variant(Box::new(Value::Byte(2)))
                    ),
                ]
            ),
            Value::I32(-1),
        ]
    );
}

#[test]
fn the_identity_given_is_what_the_server_sees() {
    let bus = FakeBus::new();
    let (server, calls) = fake_server(&bus);
    let c = bus.connect();
    let (tx, events) = unbounded::<NotificationEvent>();
    let n = Notifications::new(&c, &identity(), tx).unwrap();
    n.notify(&note("s", "b", 1)).unwrap();
    let m = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(m.body.first(), Some(&Value::Str("Example App".into())));
    assert_eq!(m.body.get(2), Some(&Value::Str("org.example.app".into())));
    assert_eq!(m.body.get(5), Some(&strings(&["default", "Open"])));
    let Some(Value::Dict(_, _, hints)) = m.body.get(6) else {
        panic!("{:?}", m.body)
    };
    assert!(hints.contains(&(
        Value::Str("desktop-entry".into()),
        Value::Variant(Box::new(Value::Str("org.example.App".into())))
    )));
    // A server that reports the label: the given label is a click; Jetty's label means nothing here. Both go
    // through one queue in order, so the first event says which counted.
    action(&server, 1, "Show");
    action(&server, 2, "Open");
    assert_eq!(events.recv_timeout(WAIT).unwrap(), clicked(2, None));
    closed(&server, 3);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        NotificationEvent::Closed { id: 3 }
    );
}

#[test]
fn urgency_above_critical_is_sent_as_critical() {
    let bus = FakeBus::new();
    let (_server, calls) = fake_server(&bus);
    let c = bus.connect();
    let n = Notifications::new(&c, &identity(), no_events()).unwrap();
    n.notify(&note("s", "b", 9)).unwrap();
    let m = calls.recv_timeout(WAIT).unwrap();
    let Some(Value::Dict(_, _, hints)) = m.body.get(6) else {
        panic!("{:?}", m.body)
    };
    assert!(hints.contains(&(
        Value::Str("urgency".into()),
        Value::Variant(Box::new(Value::Byte(2)))
    )));
}

#[test]
fn notifications_stack() {
    let bus = FakeBus::new();
    let (_server, calls) = fake_server(&bus);
    let c = bus.connect();
    let n = Notifications::new(&c, &identity(), no_events()).unwrap();
    assert_eq!(n.notify(&note("one", "", 1)).unwrap().id, 1);
    assert_eq!(n.notify(&note("two", "", 1)).unwrap().id, 2);
    for _ in 0..2 {
        let m = calls.recv_timeout(WAIT).unwrap();
        assert_eq!(m.body.get(1), Some(&Value::U32(0)), "replaces_id is 0");
    }
}

#[test]
fn close_calls_close_notification() {
    let bus = FakeBus::new();
    let (server, calls) = fake_server(&bus);
    let c = bus.connect();
    let n = Notifications::new(&c, &identity(), no_events()).unwrap();
    n.close(5, &unique(&server)).unwrap();
    let m = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(m.member.as_deref(), Some("CloseNotification"));
    assert_eq!(m.destination, Some(unique(&server)));
    assert_eq!(m.signature.as_str(), "u");
    assert_eq!(m.body, vec![Value::U32(5)]);
}

#[test]
fn a_notification_is_closed_at_the_server_that_showed_it() {
    let bus = FakeBus::new();
    let (first, first_calls) = fake_server(&bus);
    let c = bus.connect();
    let n = Notifications::new(&c, &identity(), no_events()).unwrap();
    let shown = n.notify(&note("s", "b", 1)).unwrap();
    first_calls.recv_timeout(WAIT).unwrap();
    // The first server gives the name up (it stays on the bus) and a second one takes it.
    release_name(first.connection(), NAME).unwrap();
    let (_second, second_calls) = fake_server(&bus);
    n.close(shown.id, &shown.server).unwrap();
    let m = first_calls.recv_timeout(WAIT).unwrap();
    assert_eq!(m.member.as_deref(), Some("CloseNotification"));
    assert_eq!(m.body, vec![Value::U32(shown.id)]);
    // The second server gets nothing for the first one's id: its first call is the next show.
    n.notify(&note("s", "b", 1)).unwrap();
    assert_eq!(
        second_calls.recv_timeout(WAIT).unwrap().member.as_deref(),
        Some("Notify")
    );
}

#[test]
fn a_close_needs_a_unique_name() {
    let bus = FakeBus::new();
    let (_server, calls) = fake_server(&bus);
    let c = bus.connect();
    let n = Notifications::new(&c, &identity(), no_events()).unwrap();
    // The well-known name reaches whoever owns it now, which may not be the server that gave the id.
    assert!(matches!(n.close(1, NAME), Err(DbusError::InvalidValue(_))));
    n.notify(&note("s", "b", 1)).unwrap();
    assert_eq!(
        calls.recv_timeout(WAIT).unwrap().member.as_deref(),
        Some("Notify"),
        "nothing was sent for the refused close"
    );
}

#[test]
fn the_owner_at_start_is_known() {
    let bus = FakeBus::new();
    let c = bus.connect();
    let n = Notifications::new(&c, &identity(), no_events()).unwrap();
    assert_eq!(n.owner_at_start(), None, "no server yet");
    let (server, _calls) = fake_server(&bus);
    let n = Notifications::new(&c, &identity(), no_events()).unwrap();
    assert_eq!(n.owner_at_start(), Some(unique(&server).as_str()));
}

#[test]
fn capabilities_are_read() {
    let bus = FakeBus::new();
    let (_server, _calls) = fake_server(&bus);
    let c = bus.connect();
    let n = Notifications::new(&c, &identity(), no_events()).unwrap();
    assert_eq!(
        n.capabilities().unwrap(),
        vec!["actions", "body", "body-markup"]
    );
}

#[test]
fn body_markup_is_read_from_the_capabilities() {
    let bus = FakeBus::new();
    let (_server, _calls) = fake_server(&bus);
    let c = bus.connect();
    let n = Notifications::new(&c, &identity(), no_events()).unwrap();
    assert!(n.body_markup().unwrap(), "a server listing body-markup");
    let bus = FakeBus::new();
    let c = bus.connect();
    let n = Notifications::new(&c, &identity(), no_events()).unwrap();
    let plain = bus.peer(NAME);
    plain.handle(PATH, |m: &Message| match m.member.as_deref() {
        Some("GetCapabilities") => {
            Reply::Ok(Signature::fixed("as"), vec![strings(&["actions", "body"])])
        }
        _ => Reply::unknown_method(m),
    });
    assert!(!n.body_markup().unwrap(), "a server without it");
}

#[test]
fn an_activatable_or_owned_notification_server_is_present() {
    let bus = FakeBus::new();
    let c = bus.connect();
    assert!(
        !notification_server_present(&c).unwrap(),
        "nothing on the bus"
    );
    bus.set_activatable(&["org.example.Other"]);
    assert!(
        !notification_server_present(&c).unwrap(),
        "another activatable name"
    );
    bus.set_activatable(&[NAME]);
    assert!(
        notification_server_present(&c).unwrap(),
        "activatable, not owned"
    );
    bus.set_activatable(&[]);
    let _server = bus.peer(NAME);
    assert!(
        notification_server_present(&c).unwrap(),
        "owned, not activatable"
    );
}

#[test]
fn no_server_is_an_error_not_a_hang() {
    let bus = FakeBus::new();
    let c = bus.connect();
    let n = Notifications::new(&c, &identity(), no_events()).unwrap();
    match n.notify(&note("s", "b", 1)) {
        Err(DbusError::Remote { name, .. }) => {
            assert_eq!(name, "org.freedesktop.DBus.Error.ServiceUnknown");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn click_carries_the_token() {
    let bus = FakeBus::new();
    let (server, _calls) = fake_server(&bus);
    let c = bus.connect();
    let (tx, events) = unbounded::<NotificationEvent>();
    let _n = Notifications::new(&c, &identity(), tx).unwrap();
    token(&server, 1, "tok-1");
    action(&server, 1, "default");
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        clicked(1, Some("tok-1"))
    );
    // The action reported by its label is a click too.
    token(&server, 2, "tok-2");
    action(&server, 2, "Open");
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        clicked(2, Some("tok-2"))
    );
}

#[test]
fn click_without_token() {
    let bus = FakeBus::new();
    let (server, _calls) = fake_server(&bus);
    let c = bus.connect();
    let (tx, events) = unbounded::<NotificationEvent>();
    let _n = Notifications::new(&c, &identity(), tx).unwrap();
    // No token ever comes: after the grace the click goes on without one.
    action(&server, 3, "default");
    assert_eq!(events.recv_timeout(WAIT).unwrap(), clicked(3, None));
}

#[test]
fn a_token_just_after_the_click_still_attaches() {
    let bus = FakeBus::new();
    let (server, _calls) = fake_server(&bus);
    let c = bus.connect();
    let (tx, events) = unbounded::<NotificationEvent>();
    // The clock stands still, so the token is inside the grace however slowly the test runs.
    let clock = ManualClock::new();
    let _n = Notifications::with_clock(&c, &identity(), tx, clock.clock()).unwrap();
    action(&server, 4, "some-other-action");
    action(&server, 4, "default");
    token(&server, 4, "late");
    assert_eq!(events.recv_timeout(WAIT).unwrap(), clicked(4, Some("late")));
}

#[test]
fn closed_signal_is_reported() {
    let bus = FakeBus::new();
    let (server, _calls) = fake_server(&bus);
    let c = bus.connect();
    let (tx, events) = unbounded::<NotificationEvent>();
    let clock = ManualClock::new();
    let _n = Notifications::with_clock(&c, &identity(), tx, clock.clock()).unwrap();
    closed(&server, 1);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        NotificationEvent::Closed { id: 1 }
    );
    // A click still waiting for its token goes first, without one: the server is done with that notification.
    action(&server, 5, "default");
    closed(&server, 5);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), clicked(5, None));
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        NotificationEvent::Closed { id: 5 }
    );
}

#[test]
fn signals_from_another_connection_are_ignored() {
    let bus = FakeBus::new();
    let (server, _calls) = fake_server(&bus);
    let rogue = bus.connect();
    let c = bus.connect();
    let (tx, events) = unbounded::<NotificationEvent>();
    let _n = Notifications::new(&c, &identity(), tx).unwrap();
    for (member, body) in [
        (
            "ActivationToken",
            vec![Value::U32(1), Value::Str("forged".into())],
        ),
        (
            "ActionInvoked",
            vec![Value::U32(1), Value::Str("default".into())],
        ),
    ] {
        let mut m = Message::signal(PATH, NAME, member);
        m.signature = Signature::fixed("us");
        m.body = body;
        rogue.send(m).unwrap();
    }
    // The rogue's signals were sent first; the next event is the server's.
    closed(&server, 9);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        NotificationEvent::Closed { id: 9 }
    );
}

#[test]
fn malformed_signals_are_ignored() {
    let bus = FakeBus::new();
    let (server, _calls) = fake_server(&bus);
    let c = bus.connect();
    let (tx, events) = unbounded::<NotificationEvent>();
    let _n = Notifications::new(&c, &identity(), tx).unwrap();
    emit(&server, "ActionInvoked", "s", vec![Value::Str("1".into())]);
    emit(&server, "NotificationClosed", "u", vec![Value::U32(1)]);
    closed(&server, 2);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        NotificationEvent::Closed { id: 2 }
    );
}

#[test]
fn dropping_notifications_stops_its_events() {
    let bus = FakeBus::new();
    let (_server, _calls) = fake_server(&bus);
    let c = bus.connect();
    let (tx, events) = unbounded::<NotificationEvent>();
    let n = Notifications::new(&c, &identity(), tx).unwrap();
    drop(n);
    assert_eq!(
        events.recv_timeout(WAIT),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn a_new_server_owner_is_reported_before_its_signals() {
    let bus = FakeBus::new();
    let (first, _calls) = fake_server(&bus);
    let c = bus.connect();
    let (tx, events) = unbounded::<NotificationEvent>();
    let _n = Notifications::new(&c, &identity(), tx).unwrap();
    // The same owner asking for its name again changes nothing: the next events are the restart's.
    assert_eq!(
        request_name(first.connection(), NAME).unwrap(),
        RequestNameReply::AlreadyOwner
    );
    // The server leaves and none follows: its ids are gone all the same.
    first.connection().close();
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        NotificationEvent::ServerChanged { owner: None }
    );
    // A new server, and a click on its id 1 right after it took the name: the change, naming it, comes first.
    let (second, _calls) = fake_server(&bus);
    action(&second, 1, "default");
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        NotificationEvent::ServerChanged {
            owner: Some(unique(&second))
        }
    );
    assert_eq!(events.recv_timeout(WAIT).unwrap(), clicked(1, None));
}

#[test]
fn a_first_server_after_the_client_started_is_reported() {
    let bus = FakeBus::new();
    let c = bus.connect();
    let (tx, events) = unbounded::<NotificationEvent>();
    let _n = Notifications::new(&c, &identity(), tx).unwrap();
    let (server, _calls) = fake_server(&bus);
    closed(&server, 4);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        NotificationEvent::ServerChanged {
            owner: Some(unique(&server))
        }
    );
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        NotificationEvent::Closed { id: 4 }
    );
}

#[test]
fn a_flood_of_signals_never_costs_the_owner_change() {
    let bus = FakeBus::new();
    let (first, _calls) = fake_server(&bus);
    let c = bus.connect();
    // Nobody reads the events yet, so the worker stops at the first one and the queue behind it fills.
    let (tx, events) = bounded::<NotificationEvent>(0);
    let _n = Notifications::new(&c, &identity(), tx).unwrap();
    for id in 1..=u32::try_from(SIGNAL_QUEUE + 44).unwrap() {
        closed(&first, id);
    }
    let observer = bus.connect();
    let left = crate::name_owner_changes(&observer, NAME).unwrap();
    first.connection().close();
    while left.recv_timeout(WAIT).unwrap().1.is_some() {}
    let (second, _calls) = fake_server(&bus);
    // Everything of the old server first, then both changes (it left; another came), none lost.
    let mut owners = Vec::new();
    while owners.len() < 2 {
        if let NotificationEvent::ServerChanged { owner } = events.recv_timeout(WAIT).unwrap() {
            owners.push(owner);
        }
    }
    assert_eq!(owners, [None, Some(unique(&second))]);
    closed(&second, 9999);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        NotificationEvent::Closed { id: 9999 }
    );
}
