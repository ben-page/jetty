//! The desktop-services check: is there a tray host and a notification service, and what to tell the user when
//! one is missing (once ever, fork F3).

use jetty_dbus::{Connection, notification_server_present, tray_host_present};

use crate::Hints;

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

/// Checks the session bus: a notification service is present when one owns its name or the bus can start one
/// on demand ([`notification_server_present`]); a tray host is present when a `StatusNotifierWatcher` says a host
/// has registered with it ([`tray_host_present`]). A failed call counts as absent. Blocks for its bus calls (up to
/// 5 s each against a hung peer).
pub fn check_services(c: &Connection) -> ServiceCheck {
    ServiceCheck {
        tray_host: tray_host_present(c)
            .inspect_err(|e| tracing::debug!(error = %e, "the tray host check failed"))
            .unwrap_or(false),
        notification_service: notification_server_present(c)
            .inspect_err(|e| tracing::debug!(error = %e, "the notification service check failed"))
            .unwrap_or(false),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use jetty_dbus::testing::FakeBus;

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

    #[test]
    fn nothing_on_the_bus_is_nothing_present() {
        let bus = FakeBus::new();
        assert_eq!(check_services(&bus.connect()), check(false, false));
    }
}
