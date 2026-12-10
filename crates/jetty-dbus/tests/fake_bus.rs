//! The connection layer on the in-process [`FakeBus`]: every test goes through the production `Connection::over`
//! path (SASL, Hello, the reader and dispatch threads) over real socket pairs.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, unbounded};
use jetty_dbus::testing::FakeBus;
use jetty_dbus::{
    Connection, DbusError, MatchRule, Message, MessageType, Properties, Reply, SIGNAL_QUEUE,
    Signature, Value, error_name, name_owner_changes,
};

/// Every wait in these tests: long enough never to fire on a loaded machine, short enough to fail fast.
const WAIT: Duration = Duration::from_secs(5);

fn sig(s: &str) -> Signature {
    Signature::parse(s).unwrap()
}

fn call_to(dest: &str, path: &str, interface: &str, member: &str) -> Message {
    let mut m = Message::method_call(path, member);
    m.destination = Some(dest.into());
    m.interface = Some(interface.into());
    m
}

fn with_str(mut m: Message, s: &str) -> Message {
    m.signature = sig("s");
    m.body = vec![Value::Str(s.into())];
    m
}

fn first_str(m: &Message) -> &str {
    match m.body.first() {
        Some(Value::Str(s)) => s,
        other => panic!("expected a string body, got {other:?}"),
    }
}

/// A peer handler that forwards every call it gets to a channel and answers `Echo` with its argument; anything
/// else gets `Ignore` (no reply) so the test can answer later through `send`.
fn recording_echo() -> (
    impl FnMut(&Message) -> Reply + Send + 'static,
    Receiver<Message>,
) {
    let (tx, rx) = unbounded();
    let handler = move |m: &Message| {
        tx.send(m.clone()).unwrap();
        if m.member.as_deref() == Some("Echo") {
            Reply::Ok(m.signature.clone(), m.body.clone())
        } else {
            Reply::Ignore
        }
    };
    (handler, rx)
}

#[test]
fn hello_gives_a_unique_name() {
    let bus = FakeBus::new();
    let a = bus.connect();
    let b = bus.connect();
    assert!(a.unique_name().starts_with(":1."), "{}", a.unique_name());
    assert_ne!(a.unique_name(), b.unique_name());
    let hellos: Vec<_> = bus
        .log()
        .into_iter()
        .filter(|m| m.member.as_deref() == Some("Hello"))
        .map(|m| m.sender)
        .collect();
    assert_eq!(
        hellos,
        vec![
            Some(a.unique_name().to_owned()),
            Some(b.unique_name().to_owned())
        ]
    );
}

#[test]
fn call_matches_reply_by_serial_out_of_order() {
    let bus = FakeBus::new();
    let peer = bus.peer("org.example.Svc");
    let (handler, calls) = recording_echo();
    peer.handle("/svc", handler);
    let c = bus.connect();

    // A first call the peer holds unanswered...
    let first = {
        let c = c.clone();
        thread::spawn(move || {
            let m = with_str(
                call_to("org.example.Svc", "/svc", "org.example.I", "Hold"),
                "A",
            );
            c.call(m, WAIT)
        })
    };
    let held = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(held.member.as_deref(), Some("Hold"));

    // ...then a second call that is answered first.
    let m = with_str(
        call_to("org.example.Svc", "/svc", "org.example.I", "Echo"),
        "B",
    );
    let reply = c.call(m, WAIT).unwrap();
    assert_eq!(first_str(&reply), "B");
    assert_eq!(reply.kind, MessageType::MethodReturn);

    // Now the first call's reply, matched by its serial.
    let mut late = Message::method_return(held.serial);
    late.destination = held.sender.clone();
    late.signature = sig("s");
    late.body = vec![Value::Str("A-reply".into())];
    peer.connection().send(late).unwrap();
    let reply = first.join().unwrap().unwrap();
    assert_eq!(first_str(&reply), "A-reply");
}

#[test]
fn call_times_out_and_late_reply_is_dropped() {
    let bus = FakeBus::new();
    let peer = bus.peer("org.example.Svc");
    let (handler, calls) = recording_echo();
    peer.handle("/svc", handler);
    let c = bus.connect();

    let timeout = Duration::from_millis(100);
    let started = Instant::now();
    let err = c
        .call(
            call_to("org.example.Svc", "/svc", "org.example.I", "Hold"),
            timeout,
        )
        .unwrap_err();
    assert!(matches!(err, DbusError::Timeout(_)), "{err:?}");
    assert!(started.elapsed() >= timeout);

    // The reply arrives after the caller gave up: nobody waits for it, and it does not answer the next call.
    let held = calls.recv_timeout(WAIT).unwrap();
    let mut late = Message::method_return(held.serial);
    late.destination = held.sender.clone();
    late.signature = sig("s");
    late.body = vec![Value::Str("late".into())];
    peer.connection().send(late).unwrap();

    let m = with_str(
        call_to("org.example.Svc", "/svc", "org.example.I", "Echo"),
        "next",
    );
    assert_eq!(first_str(&c.call(m, WAIT).unwrap()), "next");
}

#[test]
fn error_reply_is_an_error_with_its_name() {
    let bus = FakeBus::new();
    let peer = bus.peer("org.example.Svc");
    peer.handle("/svc", |_: &Message| {
        Reply::Error("org.example.Error.Nope".into(), "not today".into())
    });
    let c = bus.connect();
    let err = c
        .call(
            call_to("org.example.Svc", "/svc", "org.example.I", "Anything"),
            WAIT,
        )
        .unwrap_err();
    match err {
        DbusError::Remote { name, message } => {
            assert_eq!(name, "org.example.Error.Nope");
            assert_eq!(message, "not today");
        }
        other => panic!("expected a remote error, got {other:?}"),
    }
    // A destination nobody owns is the bus's error.
    let err = c
        .call(
            call_to("org.example.Nobody", "/x", "org.example.I", "M"),
            WAIT,
        )
        .unwrap_err();
    assert!(
        matches!(&err, DbusError::Remote { name, .. } if name == "org.freedesktop.DBus.Error.ServiceUnknown"),
        "{err:?}"
    );
}

#[test]
fn signals_are_filtered_by_rule() {
    let bus = FakeBus::new();
    let peer = bus.peer("org.example.Svc");
    let c = bus.connect();
    let rule = MatchRule::new()
        .path("/a")
        .interface("org.example.I")
        .member("Ping")
        .arg0("it's");
    let rx = c.signals(rule).unwrap();

    // The bus got the rule string, apostrophe escaped as the spec says.
    let add = bus
        .log()
        .into_iter()
        .find(|m| m.member.as_deref() == Some("AddMatch"))
        .unwrap();
    assert_eq!(
        first_str(&add),
        "type='signal',path='/a',interface='org.example.I',member='Ping',arg0='it'\\''s'"
    );

    let emit = |path: &str, interface: &str, member: &str, arg: &str| {
        peer.emit(path, interface, member, "s", vec![Value::Str(arg.into())])
            .unwrap();
    };
    emit("/a", "org.example.I", "Ping", "it's"); // matches
    emit("/b", "org.example.I", "Ping", "it's"); // other path
    emit("/a", "org.example.J", "Ping", "it's"); // other interface
    emit("/a", "org.example.I", "Pong", "it's"); // other member
    emit("/a", "org.example.I", "Ping", "other"); // other arg0
    emit("/a", "org.example.I", "Ping", "it's"); // matches

    // The fake bus broadcasts every signal, so only the local filter stands between them and the receiver.
    for _ in 0..2 {
        let m = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(m.path.as_deref(), Some("/a"));
        assert_eq!(m.member.as_deref(), Some("Ping"));
        assert_eq!(m.sender.as_deref(), Some(peer.connection().unique_name()));
        assert_eq!(first_str(&m), "it's");
    }
    assert!(
        rx.try_recv().is_err(),
        "the second match was the last signal"
    );

    // A sender given as a unique name is filtered locally too.
    let other = bus.peer("org.example.Other");
    let from_peer = c
        .signals(
            MatchRule::new()
                .sender(peer.connection().unique_name())
                .member("Tick"),
        )
        .unwrap();
    other
        .emit(
            "/t",
            "org.example.I",
            "Tick",
            "s",
            vec![Value::Str("no".into())],
        )
        .unwrap();
    peer.emit(
        "/t",
        "org.example.I",
        "Tick",
        "s",
        vec![Value::Str("yes".into())],
    )
    .unwrap();
    assert_eq!(first_str(&from_peer.recv_timeout(WAIT).unwrap()), "yes");
}

#[test]
fn exported_object_answers_and_unknown_method_is_an_error() {
    let bus = FakeBus::new();
    let c = bus.connect();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&calls);
    c.export(
        "/obj",
        Box::new(move |m: &Message| {
            seen.lock().unwrap().push(m.serial);
            match m.member.as_deref() {
                Some("Echo") => Reply::Ok(m.signature.clone(), m.body.clone()),
                _ => Reply::unknown_method(m),
            }
        }),
    )
    .unwrap();
    assert!(matches!(
        c.export("/obj", Box::new(|m: &Message| Reply::unknown_method(m))),
        Err(DbusError::PathInUse(_))
    ));

    let caller = bus.connect();
    let to_c = |path: &str, member: &str| call_to(c.unique_name(), path, "org.example.I", member);
    let reply = caller
        .call(with_str(to_c("/obj", "Echo"), "hi"), WAIT)
        .unwrap();
    assert_eq!(first_str(&reply), "hi");

    let err = caller.call(to_c("/obj", "Nope"), WAIT).unwrap_err();
    assert!(
        matches!(&err, DbusError::Remote { name, .. } if name == error_name::UNKNOWN_METHOD),
        "{err:?}"
    );
    let err = caller.call(to_c("/missing", "Echo"), WAIT).unwrap_err();
    assert!(
        matches!(&err, DbusError::Remote { name, .. } if name == error_name::UNKNOWN_OBJECT),
        "{err:?}"
    );

    // A call flagged no-reply runs the handler but is never answered, not even with an error.
    let mut quiet = with_str(to_c("/obj", "Echo"), "shh");
    quiet.no_reply = true;
    let quiet_serial = caller.send(quiet).unwrap();
    let mut quiet_missing = to_c("/missing", "Echo");
    quiet_missing.no_reply = true;
    let missing_serial = caller.send(quiet_missing).unwrap();
    // Calls are handled in order: once this one is answered, the quiet ones were handled.
    caller
        .call(with_str(to_c("/obj", "Echo"), "sync"), WAIT)
        .unwrap();
    assert!(calls.lock().unwrap().contains(&quiet_serial));
    let answered: Vec<_> = bus
        .log()
        .into_iter()
        .filter(|m| m.sender.as_deref() == Some(c.unique_name()))
        .filter_map(|m| m.reply_serial)
        .collect();
    assert!(!answered.contains(&quiet_serial), "{answered:?}");
    assert!(!answered.contains(&missing_serial), "{answered:?}");
}

#[test]
fn properties_get_and_get_all() {
    let bus = FakeBus::new();
    let c = bus.connect();
    let mut props = Properties::new();
    assert!(props.set("org.example.I", "Name", Value::Str("jetty".into())));
    assert!(props.set("org.example.I", "Count", Value::U32(3)));
    assert!(
        !props.set("org.example.I", "Count", Value::U32(3)),
        "an unchanged value is not a change"
    );
    c.export("/p", Box::new(props)).unwrap();

    let caller = bus.connect();
    let props_call = |member: &str, body: Vec<Value>, s: &str| {
        let mut m = call_to(
            c.unique_name(),
            "/p",
            "org.freedesktop.DBus.Properties",
            member,
        );
        m.signature = sig(s);
        m.body = body;
        caller.call(m, WAIT)
    };
    let s = |v: &str| Value::Str(v.into());

    let got = props_call("Get", vec![s("org.example.I"), s("Name")], "ss").unwrap();
    assert_eq!(got.signature, sig("v"));
    assert_eq!(got.body, vec![Value::Variant(Box::new(s("jetty")))]);

    let all = props_call("GetAll", vec![s("org.example.I")], "s").unwrap();
    assert_eq!(all.signature, sig("a{sv}"));
    assert_eq!(
        all.body,
        vec![Value::Dict(
            sig("s"),
            sig("v"),
            vec![
                (s("Count"), Value::Variant(Box::new(Value::U32(3)))),
                (s("Name"), Value::Variant(Box::new(s("jetty")))),
            ]
        )]
    );

    let remote = |r: Result<Message, DbusError>| match r {
        Err(DbusError::Remote { name, .. }) => name,
        other => panic!("expected a remote error, got {other:?}"),
    };
    assert_eq!(
        remote(props_call("Get", vec![s("org.example.I"), s("Nope")], "ss")),
        error_name::UNKNOWN_PROPERTY
    );
    assert_eq!(
        remote(props_call("Get", vec![s("org.example.J"), s("Name")], "ss")),
        error_name::UNKNOWN_INTERFACE
    );
    assert_eq!(
        remote(props_call(
            "Set",
            vec![
                s("org.example.I"),
                s("Name"),
                Value::Variant(Box::new(s("x")))
            ],
            "ssv"
        )),
        error_name::PROPERTY_READ_ONLY
    );
    assert_eq!(
        remote(props_call("Get", vec![s("org.example.I")], "s")),
        error_name::INVALID_ARGS
    );
}

#[test]
fn a_panicking_handler_is_answered_failed_and_the_next_call_still_works() {
    let bus = FakeBus::new();
    let c = bus.connect();
    c.export(
        "/boom",
        Box::new(|m: &Message| {
            assert!(
                m.member.as_deref() != Some("Panic"),
                "the handler panics on purpose"
            );
            Reply::empty()
        }),
    )
    .unwrap();
    let caller = bus.connect();
    let to_c = |member: &str| call_to(c.unique_name(), "/boom", "org.example.I", member);
    let err = caller.call(to_c("Panic"), WAIT).unwrap_err();
    assert!(
        matches!(&err, DbusError::Remote { name, .. } if name == error_name::FAILED),
        "{err:?}"
    );
    caller.call(to_c("Fine"), WAIT).unwrap();
}

#[test]
fn a_closed_connection_refuses_calls() {
    let bus = FakeBus::new();
    let c = bus.connect();
    c.close();
    assert!(matches!(
        jetty_dbus::name_has_owner(&c, "org.example.Svc"),
        Err(DbusError::Disconnected)
    ));
}

#[test]
fn bus_going_away_fails_pending_calls() {
    let bus = FakeBus::new();
    let peer = bus.peer("org.example.Svc");
    let (handler, calls) = recording_echo();
    peer.handle("/svc", handler);
    let c = bus.connect();
    let rx = c.signals(MatchRule::new().member("Never")).unwrap();

    let pending = {
        let c = c.clone();
        thread::spawn(move || {
            c.call(
                call_to("org.example.Svc", "/svc", "org.example.I", "Hold"),
                WAIT * 4,
            )
        })
    };
    calls.recv_timeout(WAIT).unwrap();
    let started = Instant::now();
    drop(bus);
    let err = pending.join().unwrap().unwrap_err();
    assert!(matches!(err, DbusError::Disconnected), "{err:?}");
    assert!(started.elapsed() < WAIT, "failed at once, not by timeout");
    // The signal channel closes, and later calls fail without waiting.
    assert!(matches!(
        rx.recv_timeout(WAIT),
        Err(RecvTimeoutError::Disconnected)
    ));
    assert!(matches!(
        c.call(
            call_to("org.example.Svc", "/svc", "org.example.I", "Echo"),
            WAIT
        ),
        Err(DbusError::Disconnected)
    ));
    assert!(matches!(
        c.emit("/a", "org.example.I", "M", "", vec![]),
        Err(DbusError::Disconnected)
    ));
}

#[test]
fn a_call_whose_recipient_leaves_unanswered_fails_with_no_reply() {
    let bus = FakeBus::new();
    let peer = bus.peer("org.example.Svc");
    let (handler, calls) = recording_echo();
    peer.handle("/svc", handler);
    let c = bus.connect();
    let pending = {
        let c = c.clone();
        thread::spawn(move || {
            c.call(
                call_to("org.example.Svc", "/svc", "org.example.I", "Hold"),
                WAIT * 4,
            )
        })
    };
    calls.recv_timeout(WAIT).unwrap();
    // The recipient leaves without replying: the bus answers for it, as dbus-daemon does.
    let started = Instant::now();
    peer.connection().close();
    let err = pending.join().unwrap().unwrap_err();
    assert!(
        matches!(&err, DbusError::Remote { name, .. } if name == "org.freedesktop.DBus.Error.NoReply"),
        "{err:?}"
    );
    assert!(started.elapsed() < WAIT, "failed at once, not by timeout");
    // An answered call leaves nothing pending: the next one to a new owner works as usual.
    let next = bus.peer("org.example.Svc");
    let (handler, _calls) = recording_echo();
    next.handle("/svc", handler);
    let reply = c
        .call(
            with_str(
                call_to("org.example.Svc", "/svc", "org.example.I", "Echo"),
                "hi",
            ),
            WAIT,
        )
        .unwrap();
    assert_eq!(first_str(&reply), "hi");
}

#[test]
fn name_owner_changes_are_reported() {
    let bus = FakeBus::new();
    let c = bus.connect();
    let changes = name_owner_changes(&c, "org.example.Svc").unwrap();
    let peer = bus.peer("org.example.Svc");
    let owner = peer.connection().unique_name().to_owned();
    assert_eq!(
        changes.recv_timeout(WAIT).unwrap(),
        (None, Some(owner.clone()))
    );
    // Another name's changes are filtered out (arg0), and so is the peer's own unique name going away.
    let _other = bus.peer("org.example.Other");
    peer.connection().close();
    assert_eq!(changes.recv_timeout(WAIT).unwrap(), (Some(owner), None));
}

#[test]
fn slow_handler_does_not_stall_replies() {
    let bus = FakeBus::new();
    let peer = bus.peer("org.example.Svc");
    let (handler, _calls) = recording_echo();
    peer.handle("/svc", handler);
    let c = bus.connect();
    let (release, wait) = unbounded::<()>();
    let (entered, in_handler) = unbounded::<()>();
    c.export(
        "/slow",
        Box::new(move |_: &Message| {
            entered.send(()).unwrap();
            wait.recv_timeout(WAIT).ok();
            Reply::Ok(Signature::default(), vec![])
        }),
    )
    .unwrap();

    let slow = {
        let caller = peer.connection().clone();
        let dest = c.unique_name().to_owned();
        thread::spawn(move || caller.call(call_to(&dest, "/slow", "org.example.I", "Slow"), WAIT))
    };
    in_handler.recv_timeout(WAIT).unwrap();
    // The dispatch thread is busy; the reader still delivers this reply.
    let m = with_str(
        call_to("org.example.Svc", "/svc", "org.example.I", "Echo"),
        "fast",
    );
    assert_eq!(first_str(&c.call(m, WAIT).unwrap()), "fast");
    release.send(()).unwrap();
    slow.join().unwrap().unwrap();
}

#[test]
fn full_signal_channel_drops_and_dropped_receiver_removes_the_match() {
    let bus = FakeBus::new();
    let peer = bus.peer("org.example.Svc");
    let c = bus.connect();
    let unread = c.signals(MatchRule::new().member("Flood")).unwrap();
    let gone = c.signals(MatchRule::new().member("Gone")).unwrap();
    let sync = c.signals(MatchRule::new().member("Sync")).unwrap();
    drop(gone);

    for i in 0..SIGNAL_QUEUE + 10 {
        peer.emit(
            "/f",
            "org.example.I",
            "Flood",
            "u",
            vec![Value::U32(u32::try_from(i).unwrap())],
        )
        .unwrap();
    }
    peer.emit("/f", "org.example.I", "Gone", "", vec![])
        .unwrap();
    peer.emit("/f", "org.example.I", "Sync", "", vec![])
        .unwrap();
    sync.recv_timeout(WAIT).unwrap();

    // The reader never blocked: the queue holds the first SIGNAL_QUEUE, the rest were dropped.
    let got: Vec<_> = unread.try_iter().collect();
    assert_eq!(got.len(), SIGNAL_QUEUE);
    assert_eq!(got.first().unwrap().body, vec![Value::U32(0)]);

    // The dropped receiver's rule was removed from the bus. A bus call written after it orders the log.
    jetty_dbus::name_has_owner(&c, "org.example.Svc").unwrap();
    let removed: Vec<_> = bus
        .log()
        .into_iter()
        .filter(|m| m.member.as_deref() == Some("RemoveMatch"))
        .map(|m| first_str(&m).to_owned())
        .collect();
    assert_eq!(removed, vec!["type='signal',member='Gone'".to_owned()]);
}

/// A frame of type 9: the Hello call with its type byte changed.
fn unknown_type_frame() -> Vec<u8> {
    let mut m = Message::method_call("/org/freedesktop/DBus", "Hello");
    m.serial = 7;
    let mut bytes = m.encode().unwrap();
    bytes[1] = 9;
    bytes
}

/// A signal frame whose body is `ay` of `n` bytes.
fn big_signal(n: usize) -> Vec<u8> {
    let mut m = Message::signal("/big", "org.example.I", "Big");
    m.serial = 8;
    m.signature = sig("ay");
    m.body = vec![Value::Bytes(Vec::new())];
    let mut bytes = m.encode().unwrap();
    // Patch the array length and the body length, then append the bytes: the encoder caps arrays itself.
    let body_len = 4 + n;
    let array_at = bytes.len() - 4;
    bytes[array_at..].copy_from_slice(&u32::try_from(n).unwrap().to_le_bytes());
    bytes[4..8].copy_from_slice(&u32::try_from(body_len).unwrap().to_le_bytes());
    bytes.resize(bytes.len() + n, 0xAB);
    bytes
}

#[test]
fn unknown_and_oversized_frames_are_skipped() {
    let bus = FakeBus::new();
    let peer = bus.peer("org.example.Svc");
    let c = bus.connect();
    let rx = c.signals(MatchRule::new().member("After")).unwrap();

    bus.send_raw(c.unique_name(), &unknown_type_frame());
    // Over MAX_MESSAGE: discarded without being allocated, and the stream stays in step.
    bus.send_raw(c.unique_name(), &big_signal(jetty_dbus::MAX_MESSAGE + 4096));
    // A frame of legal size that does not decode (an invalid boolean) is skipped too.
    let mut bad = Message::signal("/a", "org.example.I", "After");
    bad.serial = 9;
    bad.signature = sig("b");
    bad.body = vec![Value::Bool(true)];
    let mut bad = bad.encode().unwrap();
    let last = bad.len() - 4;
    bad[last] = 2;
    bus.send_raw(c.unique_name(), &bad);

    peer.emit(
        "/a",
        "org.example.I",
        "After",
        "s",
        vec![Value::Str("ok".into())],
    )
    .unwrap();
    let m = rx.recv_timeout(WAIT).unwrap();
    assert_eq!(first_str(&m), "ok");
    assert!(jetty_dbus::name_has_owner(&c, "org.example.Svc").unwrap());
}

#[test]
fn a_frame_that_cannot_be_resynchronised_ends_the_connection() {
    let bus = FakeBus::new();
    let c = bus.connect();
    let rx = c.signals(MatchRule::new().member("Never")).unwrap();
    // An unknown byte order: nothing after it can be trusted to start a frame.
    let mut garbage = unknown_type_frame();
    garbage[0] = b'x';
    bus.send_raw(c.unique_name(), &garbage);
    assert!(
        matches!(rx.recv_timeout(WAIT), Err(RecvTimeoutError::Disconnected)),
        "the signal channel closed"
    );
    assert!(matches!(
        jetty_dbus::name_has_owner(&c, "org.example.Svc"),
        Err(DbusError::Disconnected)
    ));
}

#[test]
fn closed_reports_the_end_of_the_connection() {
    let ended = |rx: &Receiver<()>| {
        assert!(
            matches!(rx.recv_timeout(WAIT), Err(RecvTimeoutError::Disconnected)),
            "closed never receives, it disconnects"
        );
    };
    // The bus goes away.
    let bus = FakeBus::new();
    let c = bus.connect();
    let rx = c.closed();
    assert!(
        matches!(
            rx.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout)
        ),
        "open while the bus is there"
    );
    drop(bus);
    ended(&rx);
    // A receiver taken after the end is already disconnected.
    ended(&c.closed());
    // An explicit close.
    let bus = FakeBus::new();
    let c = bus.connect();
    let rx = c.closed();
    c.close();
    ended(&rx);
    // A frame that cannot be resynchronised.
    let c = bus.connect();
    let rx = c.closed();
    let mut garbage = unknown_type_frame();
    garbage[0] = b'x';
    bus.send_raw(c.unique_name(), &garbage);
    ended(&rx);
}

#[test]
fn dropping_every_clone_closes_the_connection() {
    let bus = FakeBus::new();
    let watcher = bus.connect();
    // Watch a name `c` claims after the subscription, so nothing from before it can arrive.
    let changes = name_owner_changes(&watcher, "org.example.Mine").unwrap();
    let c = bus.connect();
    let name = c.unique_name().to_owned();
    jetty_dbus::request_name(&c, "org.example.Mine").unwrap();
    assert_eq!(
        changes.recv_timeout(WAIT).unwrap(),
        (None, Some(name.clone()))
    );
    let clone = c.clone();
    drop(c);
    drop(clone);
    assert_eq!(changes.recv_timeout(WAIT).unwrap(), (Some(name), None));
}

#[test]
fn a_connection_debug_names_it() {
    let bus = FakeBus::new();
    let c: Connection = bus.connect();
    assert!(format!("{c:?}").contains(c.unique_name()));
}

/// A unicast signal (destination = our unique name) reaches us whatever our match rules say, so a rule's
/// well-known sender must be checked locally against that name's current owner.
#[test]
fn well_known_sender_is_checked_against_its_current_owner() {
    const NAME: &str = "org.example.Notify";
    let bus = FakeBus::new();
    let first = bus.peer(NAME);
    let rogue = bus.connect();
    let c = bus.connect();
    let rx = c
        .signals(
            MatchRule::new()
                .sender(NAME)
                .interface("org.example.N")
                .member("Act"),
        )
        .unwrap();
    let sync = c.signals(MatchRule::new().member("Sync")).unwrap();
    let owners = name_owner_changes(&c, NAME).unwrap();

    // A signal sent straight to `c`, then a sync signal from the same sender: once the sync arrives, the
    // first was handled.
    let unicast = |from: &Connection, member: &str, text: &str| {
        let mut m = Message::signal("/n", "org.example.N", member);
        m.destination = Some(c.unique_name().to_owned());
        m.signature = sig("s");
        m.body = vec![Value::Str(text.into())];
        from.send(m).unwrap();
    };
    let synced = |from: &Connection| {
        unicast(from, "Sync", "");
        sync.recv_timeout(WAIT).unwrap();
    };

    unicast(&rogue, "Act", "forged");
    synced(&rogue);
    first
        .emit(
            "/n",
            "org.example.N",
            "Act",
            "s",
            vec![Value::Str("first".into())],
        )
        .unwrap();
    assert_eq!(first_str(&rx.recv_timeout(WAIT).unwrap()), "first");

    // The name moves to another connection: the old owner's signals stop counting, the new one's count.
    jetty_dbus::release_name(first.connection(), NAME).unwrap();
    assert_eq!(
        owners.recv_timeout(WAIT).unwrap(),
        (Some(first.connection().unique_name().to_owned()), None)
    );
    let second = bus.peer(NAME);
    assert_eq!(
        owners.recv_timeout(WAIT).unwrap(),
        (None, Some(second.connection().unique_name().to_owned()))
    );
    unicast(first.connection(), "Act", "stale");
    synced(first.connection());
    unicast(&rogue, "Act", "forged again");
    synced(&rogue);
    second
        .emit(
            "/n",
            "org.example.N",
            "Act",
            "s",
            vec![Value::Str("second".into())],
        )
        .unwrap();
    assert_eq!(first_str(&rx.recv_timeout(WAIT).unwrap()), "second");
    assert!(rx.try_recv().is_err(), "nothing else was delivered");
}

/// While the name has no owner, nothing matches a rule naming it.
#[test]
fn well_known_sender_without_an_owner_matches_nothing() {
    let bus = FakeBus::new();
    let rogue = bus.connect();
    let c = bus.connect();
    let rx = c
        .signals(MatchRule::new().sender("org.example.Absent").member("Act"))
        .unwrap();
    let sync = c.signals(MatchRule::new().member("Sync")).unwrap();
    for member in ["Act", "Sync"] {
        let mut m = Message::signal("/n", "org.example.N", member);
        m.destination = Some(c.unique_name().to_owned());
        rogue.send(m).unwrap();
    }
    sync.recv_timeout(WAIT).unwrap();
    assert!(
        rx.try_recv().is_err(),
        "an unowned name's rule matched a signal"
    );
}

#[test]
fn peer_ping_and_machine_id_are_answered_on_any_path() {
    let bus = FakeBus::new();
    let server = bus.connect();
    let (handler, calls) = recording_echo();
    server.export("/obj", Box::new(handler)).unwrap();
    let client = bus.connect();
    for path in ["/obj", "/nowhere", "/"] {
        let ping = call_to(
            server.unique_name(),
            path,
            "org.freedesktop.DBus.Peer",
            "Ping",
        );
        let reply = client.call(ping, WAIT).unwrap();
        assert_eq!(reply.kind, MessageType::MethodReturn, "Ping on {path}");
        assert_eq!(reply.body, Vec::<Value>::new());
    }
    assert!(
        calls.try_recv().is_err(),
        "the object's handler never saw Ping"
    );
    let id = call_to(
        server.unique_name(),
        "/nowhere",
        "org.freedesktop.DBus.Peer",
        "GetMachineId",
    );
    // A machine without a machine id gets an error, never a made-up id.
    match client.call(id, WAIT) {
        Ok(reply) => {
            let id = first_str(&reply);
            assert_eq!(id.len(), 32, "{id}");
            assert!(id.bytes().all(|b| b.is_ascii_hexdigit()), "{id}");
        }
        Err(DbusError::Remote { name, .. }) => assert_eq!(name, error_name::FAILED),
        Err(e) => panic!("{e:?}"),
    }
    let other = call_to(
        server.unique_name(),
        "/nowhere",
        "org.freedesktop.DBus.Peer",
        "Nope",
    );
    match client.call(other, WAIT) {
        Err(DbusError::Remote { name, .. }) => assert_eq!(name, error_name::UNKNOWN_METHOD),
        other => panic!("{other:?}"),
    }
}

#[test]
fn activatable_names_are_listed() {
    let bus = FakeBus::new();
    let c = bus.connect();
    assert_eq!(
        jetty_dbus::list_activatable_names(&c).unwrap(),
        vec!["org.freedesktop.DBus".to_owned()],
        "the bus itself is always activatable"
    );
    bus.set_activatable(&["org.freedesktop.Notifications", "org.example.Other"]);
    let names = jetty_dbus::list_activatable_names(&c).unwrap();
    assert_eq!(
        names,
        [
            "org.freedesktop.DBus",
            "org.freedesktop.Notifications",
            "org.example.Other"
        ]
    );
    // Activatable is not owned: nobody owns the name until it is called.
    assert!(!jetty_dbus::name_has_owner(&c, "org.freedesktop.Notifications").unwrap());
    let call = bus
        .log()
        .into_iter()
        .rfind(|m| m.member.as_deref() == Some("ListActivatableNames"))
        .unwrap();
    assert_eq!(call.interface.as_deref(), Some("org.freedesktop.DBus"));
}
