//! The desktop-services check: is there a tray host and a notification service, and what to tell the user when
//! one is missing (once ever, fork F3).

use std::time::Duration;

use jetty_dbus::{
    Connection, DbusError, Message, PROPERTIES_INTERFACE, Signature, Value, list_activatable_names,
    name_has_owner,
};

use crate::Hints;

/// The notification service's bus name.
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
/// The `StatusNotifierWatcher`'s bus name and interface.
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
/// The watcher's object path.
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
/// The watcher property saying a host (a panel that shows items) has registered.
const HOST_REGISTERED: &str = "IsStatusNotifierHostRegistered";
/// How long the property read may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// What the hint says when no tray host was found.
const TRAY_HINT: &str = "No system tray was found, so Jetty shows no tray icon. On GNOME, install the \
AppIndicator extension; on a tiling window manager, use a bar with a tray, such as waybar. Window → Open Overview \
(Ctrl+Shift+O) reaches everything the tray does.";
/// What the hint says when no notification service was found.
const NOTIFICATIONS_HINT: &str = "No notification service was found, so Jetty shows no desktop notifications. \
Install one, such as mako or dunst.";

/// Which desktop services are present.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServiceCheck {
    /// A `StatusNotifierWatcher` runs and a host (a panel showing tray items) has registered with it.
    pub tray_host: bool,
    /// A notification service owns its name, or the bus can start one on demand.
    pub notification_service: bool,
}

/// The hint for what `check` found missing, leaving out what the user was already `told`; `None` when there is
/// nothing new to say.
pub fn hint_for(check: &ServiceCheck, told: &Hints) -> Option<String> {
    let parts: Vec<&str> = [
        (!check.tray_host && !told.told_tray).then_some(TRAY_HINT),
        (!check.notification_service && !told.told_notifications).then_some(NOTIFICATIONS_HINT),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// Checks the session bus: a notification service is present when `org.freedesktop.Notifications` has an owner
/// or is activatable (daemons such as dunst and mako own the name only once called); a tray host is present when
/// `org.kde.StatusNotifierWatcher` has an owner whose `IsStatusNotifierHostRegistered` is true. A failed call
/// counts as absent. Blocks for its bus calls (up to 5 s each against a hung peer).
pub fn check_services(c: &Connection) -> ServiceCheck {
    let owned = |name| {
        name_has_owner(c, name)
            .inspect_err(|e| tracing::debug!(error = %e, name, "NameHasOwner failed"))
            .unwrap_or(false)
    };
    let notification_service = owned(NOTIFICATIONS)
        || list_activatable_names(c)
            .inspect_err(|e| tracing::debug!(error = %e, "ListActivatableNames failed"))
            .is_ok_and(|names| names.iter().any(|n| n == NOTIFICATIONS));
    let tray_host = owned(WATCHER)
        && host_registered(c)
            .inspect_err(|e| tracing::debug!(error = %e, "reading {HOST_REGISTERED} failed"))
            .unwrap_or(false);
    ServiceCheck {
        tray_host,
        notification_service,
    }
}

/// The watcher's `IsStatusNotifierHostRegistered` property.
fn host_registered(c: &Connection) -> Result<bool, DbusError> {
    let mut get = Message::method_call(WATCHER_PATH, "Get");
    get.destination = Some(WATCHER.to_owned());
    get.interface = Some(PROPERTIES_INTERFACE.to_owned());
    get.signature = Signature::parse("ss")?;
    get.body = vec![
        Value::Str(WATCHER.to_owned()),
        Value::Str(HOST_REGISTERED.to_owned()),
    ];
    let reply = c.call(get, CALL_TIMEOUT)?;
    match reply.body.first() {
        Some(Value::Variant(v)) => match **v {
            Value::Bool(b) => Ok(b),
            _ => Err(DbusError::Malformed(
                "a host-registered property that is not a boolean",
            )),
        },
        _ => Err(DbusError::Malformed("a property reply without its variant")),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use jetty_dbus::Properties;
    use jetty_dbus::testing::{FakeBus, FakePeer};

    fn check(tray_host: bool, notification_service: bool) -> ServiceCheck {
        ServiceCheck {
            tray_host,
            notification_service,
        }
    }

    fn told(tray: bool, notifications: bool) -> Hints {
        Hints {
            told_tray: tray,
            told_notifications: notifications,
        }
    }

    #[test]
    fn hints_name_only_what_is_missing_and_untold() {
        assert_eq!(hint_for(&check(true, true), &told(false, false)), None);
        assert_eq!(
            hint_for(&check(false, true), &told(false, false)).as_deref(),
            Some(TRAY_HINT)
        );
        assert_eq!(
            hint_for(&check(true, false), &told(false, false)).as_deref(),
            Some(NOTIFICATIONS_HINT)
        );
        assert_eq!(
            hint_for(&check(false, false), &told(false, false)),
            Some(format!("{TRAY_HINT} {NOTIFICATIONS_HINT}"))
        );
        assert_eq!(
            hint_for(&check(false, false), &told(true, false)).as_deref(),
            Some(NOTIFICATIONS_HINT)
        );
        assert_eq!(hint_for(&check(false, false), &told(true, true)), None);
        let both = hint_for(&check(false, false), &told(false, false)).unwrap();
        assert!(
            both.len() <= jetty_protocol::MAX_DESKTOP_HINT,
            "fits the wire cap"
        );
        for name in ["AppIndicator", "waybar", "mako", "dunst"] {
            assert!(both.contains(name), "the hint names {name}");
        }
    }

    /// A watcher on `bus` whose host-registered property is `registered`.
    fn watcher(bus: &FakeBus, registered: bool) -> FakePeer {
        let peer = bus.peer(WATCHER);
        let mut props = Properties::new();
        props.set(WATCHER, HOST_REGISTERED, Value::Bool(registered));
        peer.handle(WATCHER_PATH, move |m: &Message| {
            props
                .answer(m)
                .unwrap_or_else(|| jetty_dbus::Reply::unknown_method(m))
        });
        peer
    }

    #[test]
    fn nothing_on_the_bus_is_nothing_present() {
        let bus = FakeBus::new();
        assert_eq!(check_services(&bus.connect()), check(false, false));
    }

    #[test]
    fn an_activatable_or_owned_notification_service_counts() {
        let bus = FakeBus::new();
        let c = bus.connect();
        bus.set_activatable(&["org.example.Other"]);
        assert!(
            !check_services(&c).notification_service,
            "another activatable name"
        );
        bus.set_activatable(&[NOTIFICATIONS]);
        assert!(
            check_services(&c).notification_service,
            "activatable, not owned"
        );
        bus.set_activatable(&[]);
        let _server = bus.peer(NOTIFICATIONS);
        assert!(
            check_services(&c).notification_service,
            "owned, not activatable"
        );
    }

    /// Waits until the watcher name has no owner (a closed peer's name is released by the bus thread).
    fn wait_unowned(c: &Connection) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while name_has_owner(c, WATCHER).unwrap() {
            assert!(
                std::time::Instant::now() < deadline,
                "the old watcher went away"
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_tray_host_needs_a_watcher_with_a_registered_host() {
        let bus = FakeBus::new();
        let c = bus.connect();
        let w = watcher(&bus, false);
        assert!(!check_services(&c).tray_host, "a watcher with no host");
        drop(w);
        wait_unowned(&c);
        let w = watcher(&bus, true);
        assert_eq!(check_services(&c), check(true, false));
        drop(w);
        wait_unowned(&c);
        // A watcher that does not answer the property counts as no host.
        let bare = bus.peer(WATCHER);
        bare.handle(WATCHER_PATH, |m: &Message| {
            jetty_dbus::Reply::unknown_method(m)
        });
        assert!(!check_services(&c).tray_host);
    }
}
