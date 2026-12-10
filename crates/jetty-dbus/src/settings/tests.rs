//! The settings portal against a fake portal on the in-process bus.

use std::time::{Duration, Instant};

use super::*;
use crate::Reply;
use crate::testing::{FakeBus, FakePeer};
use crate::{MessageType, Signature};

const WAIT: Duration = Duration::from_secs(5);
const NAMESPACE: &str = "org.gnome.desktop.interface";
const KEY: &str = "monospace-font-name";

/// A portal owning `org.freedesktop.portal.Desktop` whose settings object answers with `handler`.
fn fake_portal(bus: &FakeBus, handler: impl FnMut(&Message) -> Reply + Send + 'static) -> FakePeer {
    let peer = bus.peer(NAME);
    peer.handle(PATH, handler);
    peer
}

fn variant(v: Value) -> Value {
    Value::Variant(Box::new(v))
}

fn font(name: &str) -> Value {
    Value::Str(name.to_owned())
}

/// The method calls the bus routed to the portal, by member.
fn calls_to_portal(bus: &FakeBus) -> Vec<String> {
    bus.log()
        .into_iter()
        .filter(|m| m.kind == MessageType::MethodCall && m.destination.as_deref() == Some(NAME))
        .filter_map(|m| m.member)
        .collect()
}

#[test]
fn read_one_answers_the_value_inside_its_variant() {
    let bus = FakeBus::new();
    let _portal = fake_portal(&bus, |m| {
        assert_eq!(m.interface.as_deref(), Some(INTERFACE));
        assert_eq!(m.member.as_deref(), Some("ReadOne"));
        assert_eq!(m.signature.as_str(), "ss");
        assert_eq!(m.body, [font(NAMESPACE), font(KEY)]);
        Reply::Ok(Signature::fixed("v"), vec![variant(font("Hack  10"))])
    });
    let c = bus.connect();
    let value = read_setting(&c, NAMESPACE, KEY, WAIT).unwrap();
    assert_eq!(value, font("Hack  10"));
    assert_eq!(calls_to_portal(&bus), ["ReadOne"]);
}

#[test]
fn an_old_portal_is_asked_with_read_and_its_extra_variant_is_removed() {
    let bus = FakeBus::new();
    let _portal = fake_portal(&bus, |m| match m.member.as_deref() {
        Some("Read") => Reply::Ok(
            Signature::fixed("v"),
            vec![variant(variant(font("Source Code Pro 11")))],
        ),
        _ => Reply::unknown_method(m),
    });
    let c = bus.connect();
    let value = read_setting(&c, NAMESPACE, KEY, WAIT).unwrap();
    assert_eq!(value, font("Source Code Pro 11"));
    assert_eq!(calls_to_portal(&bus), ["ReadOne", "Read"]);
}

#[test]
fn an_unknown_setting_is_the_portals_error() {
    let bus = FakeBus::new();
    let _portal = fake_portal(&bus, |_| {
        Reply::Error(
            "org.freedesktop.portal.Error.NotFound".into(),
            "Requested setting not found".into(),
        )
    });
    let c = bus.connect();
    match read_setting(&c, NAMESPACE, KEY, WAIT) {
        Err(DbusError::Remote { name, .. }) => {
            assert_eq!(name, "org.freedesktop.portal.Error.NotFound");
        }
        other => panic!("expected the portal's error, got {other:?}"),
    }
    assert_eq!(
        calls_to_portal(&bus),
        ["ReadOne"],
        "Read is asked only for an unknown method"
    );
}

#[test]
fn no_portal_is_an_error() {
    let bus = FakeBus::new();
    let c = bus.connect();
    match read_setting(&c, NAMESPACE, KEY, WAIT) {
        Err(DbusError::Remote { name, .. }) => {
            assert_eq!(name, "org.freedesktop.DBus.Error.ServiceUnknown");
        }
        other => panic!("expected ServiceUnknown, got {other:?}"),
    }
}

#[test]
fn a_reply_without_a_variant_is_malformed() {
    let bus = FakeBus::new();
    let _portal = fake_portal(&bus, |_| {
        Reply::Ok(Signature::fixed("s"), vec![font("Hack 10")])
    });
    let c = bus.connect();
    assert!(matches!(
        read_setting(&c, NAMESPACE, KEY, WAIT),
        Err(DbusError::Malformed(_))
    ));
}

#[test]
fn a_silent_portal_times_out_within_the_limit() {
    let bus = FakeBus::new();
    let _portal = fake_portal(&bus, |_| Reply::Ignore);
    let c = bus.connect();
    let started = Instant::now();
    let limit = Duration::from_millis(100);
    assert!(matches!(
        read_setting(&c, NAMESPACE, KEY, limit),
        Err(DbusError::Timeout(_))
    ));
    assert!(
        started.elapsed() < WAIT,
        "gave up after {:?}",
        started.elapsed()
    );
}

#[test]
fn the_fallback_to_read_shares_the_one_limit() {
    let bus = FakeBus::new();
    let limit = Duration::from_millis(1000);
    let _portal = fake_portal(&bus, |m| {
        // `ReadOne` is refused at 800 ms, so `Read` has at most 200 ms of the limit left; its answer
        // comes 600 ms after it is asked, always too late for the shared limit (load only makes it
        // later), and in time for a fresh 1000 ms limit.
        if m.member.as_deref() == Some("ReadOne") {
            std::thread::sleep(Duration::from_millis(800));
            return Reply::unknown_method(m);
        }
        std::thread::sleep(Duration::from_millis(600));
        Reply::Ok(
            Signature::fixed("v"),
            vec![variant(variant(font("Hack 10")))],
        )
    });
    let c = bus.connect();
    let started = Instant::now();
    let read = read_setting(&c, NAMESPACE, KEY, limit);
    assert!(matches!(read, Err(DbusError::Timeout(_))), "{read:?}");
    assert!(
        started.elapsed() < WAIT,
        "gave up after {:?}",
        started.elapsed()
    );
}
