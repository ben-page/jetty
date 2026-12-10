//! The desktop's settings, read through the XDG settings portal on the session bus with `jetty-dbus` (feature
//! `desktop-settings`, which only the UI enables: the server never links D-Bus, ADR-0021).
//!
//! The portal (`xdg-desktop-portal`) answers on GNOME, KDE Plasma and the other desktops with a portal backend,
//! in GNOME's keys: Plasma's backend reports its fixed-width font as `org.gnome.desktop.interface`
//! `monospace-font-name` too.

use std::sync::mpsc::{Receiver, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use jetty_dbus::{Connection, DbusError, Value, read_setting};

mod pango;

/// The settings namespace that holds the monospace font.
const INTERFACE: &str = "org.gnome.desktop.interface";
/// The setting naming the desktop's monospace font, as a Pango font description (`"Hack  10"`).
const MONOSPACE_FONT: &str = "monospace-font-name";

/// How long [`MonospaceQuery::answer`] waits, from [`MonospaceQuery::start`], for the session bus and the portal
/// in all. A running portal answers in milliseconds; the second covers the bus starting the portal on demand for
/// the first window of a session. It never adds to the window's start: fontconfig is asked meanwhile, for up to
/// 2 s (`font::ASK_TIMEOUT`).
const PORTAL_TIMEOUT: Duration = Duration::from_secs(1);

/// The desktop's monospace font, asked on a background thread so that its wait overlaps other work: connect to
/// the session bus, read `monospace-font-name` from the settings portal, disconnect.
#[derive(Debug)]
pub(crate) struct MonospaceQuery {
    /// The thread's answer; `None` when the thread could not start.
    answer: Option<Receiver<Vec<String>>>,
    /// When [`MonospaceQuery::answer`] stops waiting.
    deadline: Instant,
}

impl MonospaceQuery {
    /// Starts asking the session bus's settings portal, authenticating as our effective uid.
    pub(crate) fn start() -> Self {
        Self::start_with(|| Connection::session(crate::own_euid()), PORTAL_TIMEOUT)
    }

    /// Starts a thread that connects with `connect`, reads the setting with what remains of `timeout`, and closes
    /// the connection.
    fn start_with(
        connect: impl FnOnce() -> Result<Connection, DbusError> + Send + 'static,
        timeout: Duration,
    ) -> Self {
        let deadline = Instant::now() + timeout;
        let (tx, rx) = sync_channel(1);
        let spawned = thread::Builder::new()
            .name("desktop-settings".into())
            .spawn(move || {
                let families = connect().map_or_else(
                    |_| Vec::new(),
                    |c| {
                        // A connect that took the whole limit reads nothing: the answer would be late,
                        // and the call could start the portal for nobody.
                        let left = deadline.saturating_duration_since(Instant::now());
                        let families = if left.is_zero() {
                            Vec::new()
                        } else {
                            monospace_families(&c, left)
                        };
                        c.close();
                        families
                    },
                );
                // Nobody waits any more when the answer came too late.
                let _ = tx.send(families);
            });
        Self {
            answer: spawned.ok().map(|_| rx),
            deadline,
        }
    }

    /// The family names the desktop's monospace font gives, in the order to try them (see `pango::families`):
    /// blocks until the thread answers or the deadline passes. Empty, "no answer", when there is no session bus,
    /// no portal or no such setting, when the setting is not a string or names no family, or when the answer is
    /// late. A late thread is left to finish alone and closes its connection when it does. Its connect has no limit
    /// (a Unix socket connect blocks while a frozen bus's backlog is full), each read of the handshake waits up to
    /// `jetty-dbus`'s 10 s, and the setting's read waits only for what remains of the limit. So a thread may stay
    /// parked, at most one per window process (the query runs once, at window start); it holds no lock and
    /// nobody waits for it.
    pub(crate) fn answer(self) -> Vec<String> {
        let Some(rx) = self.answer else {
            return Vec::new();
        };
        rx.recv_timeout(self.deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_default()
    }
}

/// The family names of the portal's `monospace-font-name` on `c`, read within `timeout`; empty on any failure.
fn monospace_families(c: &Connection, timeout: Duration) -> Vec<String> {
    match read_setting(c, INTERFACE, MONOSPACE_FONT, timeout) {
        Ok(Value::Str(description)) => pango::families(&description),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No family: no answer.
    const NONE: [&str; 0] = [];
    use jetty_dbus::testing::FakeBus;
    use jetty_dbus::{Message, Reply, Signature};
    use std::sync::mpsc::channel;

    const WAIT: Duration = Duration::from_secs(5);
    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";

    /// A portal on `bus` whose settings object answers with `handler`; returns the client connection to query it
    /// from. The peer lives as long as the bus.
    fn portal(
        bus: &FakeBus,
        handler: impl FnMut(&Message) -> Reply + Send + 'static,
    ) -> (jetty_dbus::testing::FakePeer, Connection) {
        let peer = bus.peer(PORTAL);
        peer.handle(PATH, handler);
        (peer, bus.connect())
    }

    /// A portal answering `ReadOne` for the monospace font with `value`, and nothing else.
    fn portal_with(bus: &FakeBus, value: Value) -> (jetty_dbus::testing::FakePeer, Connection) {
        portal(bus, move |m| {
            let asked = [
                Value::Str(INTERFACE.to_owned()),
                Value::Str(MONOSPACE_FONT.to_owned()),
            ];
            if m.member.as_deref() == Some("ReadOne") && m.body == asked {
                Reply::Ok(
                    Signature::parse("v").unwrap(),
                    vec![Value::Variant(Box::new(value.clone()))],
                )
            } else {
                Reply::unknown_method(m)
            }
        })
    }

    fn ask(c: Connection, timeout: Duration) -> Vec<String> {
        MonospaceQuery::start_with(move || Ok(c), timeout).answer()
    }

    #[test]
    fn the_portals_font_answers_its_families() {
        let bus = FakeBus::new();
        let (_peer, c) = portal_with(&bus, Value::Str("Hack  10".into()));
        assert_eq!(ask(c, WAIT), ["Hack"]);

        let bus = FakeBus::new();
        let (_peer, c) = portal_with(&bus, Value::Str("DejaVu Sans Mono Bold 10.5".into()));
        assert_eq!(ask(c, WAIT), ["DejaVu Sans Mono Bold", "DejaVu Sans Mono"]);
    }

    #[test]
    fn the_connection_is_closed_after_the_read() {
        let bus = FakeBus::new();
        let (_peer, c) = portal_with(&bus, Value::Str("Hack 10".into()));
        let closed = c.closed();
        assert_eq!(ask(c, WAIT), ["Hack"]);
        // The channel ends, rather than timing out, once the connection has closed.
        let ended = closed.recv_timeout(WAIT);
        assert!(matches!(&ended, Err(e) if e.is_disconnected()), "{ended:?}");
    }

    #[test]
    fn a_value_that_is_not_a_string_is_no_answer() {
        let bus = FakeBus::new();
        let (_peer, c) = portal_with(&bus, Value::U32(10));
        assert_eq!(ask(c, WAIT), NONE);
    }

    #[test]
    fn the_generic_monospace_is_no_answer() {
        let bus = FakeBus::new();
        let (_peer, c) = portal_with(&bus, Value::Str("Monospace 11".into()));
        assert_eq!(ask(c, WAIT), NONE);
    }

    #[test]
    fn no_portal_is_no_answer() {
        let bus = FakeBus::new();
        assert_eq!(ask(bus.connect(), WAIT), NONE);
    }

    #[test]
    fn no_bus_is_no_answer() {
        let answer = MonospaceQuery::start_with(|| Err(DbusError::NoSessionBus), WAIT).answer();
        assert_eq!(answer, NONE);
    }

    #[test]
    fn a_silent_portal_is_no_answer_by_the_deadline() {
        let bus = FakeBus::new();
        let (_peer, c) = portal(&bus, |_| Reply::Ignore);
        let started = Instant::now();
        assert_eq!(ask(c, Duration::from_millis(100)), NONE);
        assert!(
            started.elapsed() < WAIT,
            "gave up after {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_connect_that_takes_the_whole_limit_reads_nothing() {
        let bus = FakeBus::new();
        let (_peer, c) = portal_with(&bus, Value::Str("Hack 10".into()));
        let closed = c.closed();
        let limit = Duration::from_millis(50);
        let query = MonospaceQuery::start_with(
            move || {
                std::thread::sleep(limit * 2);
                Ok(c)
            },
            limit,
        );
        assert_eq!(query.answer(), NONE);
        // The thread closes its connection once it has decided.
        let ended = closed.recv_timeout(WAIT);
        assert!(matches!(&ended, Err(e) if e.is_disconnected()), "{ended:?}");
        // A call written before the close reaches the bus's log within moments; give it 500 ms.
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until {
            let asked = bus
                .log()
                .iter()
                .any(|m| m.member.as_deref() == Some("ReadOne"));
            assert!(!asked, "ReadOne was sent with no time left");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_bus_that_never_connects_is_no_answer_by_the_deadline() {
        // The handshake's own limit is 10 s; the wait is the query's, not the handshake's.
        let (release, blocked) = channel::<()>();
        let started = Instant::now();
        let query = MonospaceQuery::start_with(
            move || {
                let _ = blocked.recv();
                Err(DbusError::Disconnected)
            },
            Duration::from_millis(100),
        );
        assert_eq!(query.answer(), NONE);
        assert!(
            started.elapsed() < WAIT,
            "gave up after {:?}",
            started.elapsed()
        );
        drop(release);
    }
}
