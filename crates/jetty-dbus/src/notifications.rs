//! Desktop notifications: the client side of the freedesktop Notifications specification
//! (`org.freedesktop.Notifications`).
//!
//! [`Notifications::notify`] shows one notification and returns the id the server gave it; every call is a new
//! notification (`replaces_id` 0), so they stack. Each carries the caller's [`AppIdentity`]. A worker thread
//! (`dbus-notify`) turns the server's signals into [`NotificationEvent`]s: a click on the notification (its
//! default action, labelled with the identity's click label), with the XDG activation token the server sent for
//! it, and the notification closing.
//!
//! Text goes to the server as given. The specification lets a server that lists `body-markup` in its
//! capabilities parse the body as markup, so the caller escapes the body only for such a server
//! ([`Notifications::body_markup`]); the summary is always plain text and is never escaped.

use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, after, bounded, never, select, unbounded};

use crate::conn::Delivery;
use crate::rule::owner_rule;
use crate::token::{Clock, Pairing, system_clock};
use crate::{
    AppIdentity, Connection, DbusError, MatchRule, Message, SIGNAL_QUEUE, Signature, Value,
    list_activatable_names, name_has_owner,
};

/// The notification server's bus name, which is also its interface's name.
const NAME: &str = "org.freedesktop.Notifications";
/// The notification server's object.
const PATH: &str = "/org/freedesktop/Notifications";
/// The key of the default action: a click on the notification. Every notification offers it, and only it.
const DEFAULT_ACTION: &str = "default";
/// The capability that says the server parses bodies as markup.
const BODY_MARKUP: &str = "body-markup";
/// The highest urgency the specification defines (critical).
const MAX_URGENCY: u8 = 2;
/// How long a click waits for its activation token when the server sends the token after the click.
const CLICK_GRACE: Duration = Duration::from_millis(50);
/// How long a call to the server may take. A server started on demand by the bus answers its first call late.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// One notification to show.
///
/// Its fields are public so callers build it as a literal; it is not `#[non_exhaustive]` for that reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    /// The summary (the title line): plain text, never parsed as markup.
    pub summary: String,
    /// The body. A server that lists `body-markup` parses it as markup: escape it for such a server.
    pub body: String,
    /// The urgency: 0 low, 1 normal, 2 critical; anything higher is sent as critical.
    pub urgency: u8,
}

/// What the notification server reports about the notifications.
///
/// A server that broadcasts its signals reports other applications' notifications too: ignore an id that
/// [`Notifications::notify`] did not return.
///
/// Not `#[non_exhaustive]`: a new kind of event must reach every caller's conversion as a compile error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationEvent {
    /// The user clicked the notification (or its button).
    Clicked {
        /// The notification's id.
        id: u32,
        /// The XDG activation token the server sent for the click, to raise a window with; `None` when the
        /// server sent none (or an invalid one) in time.
        token: Option<String>,
    },
    /// The notification closed: it expired, the user dismissed it, or it was closed by a call.
    Closed {
        /// The notification's id.
        id: u32,
    },
    /// The owner of the server's name changed: a server started, was replaced, or went away. Every id the
    /// old server issued means nothing now (the new one numbers from 1 again) and the new server's
    /// capabilities may differ. It reaches the receiver before any signal of the new owner.
    ServerChanged,
}

/// The connection's notification client. Dropping it stops its events.
#[derive(Debug)]
pub struct Notifications {
    conn: Connection,
    identity: AppIdentity,
    /// Dropped with `self`, which ends the worker thread.
    _stop: Sender<()>,
}

impl Notifications {
    /// Subscribes to the server's `ActivationToken`, `ActionInvoked` and `NotificationClosed` signals (one rule
    /// for the server's interface, so they arrive in the order the server sent them) and starts the worker that
    /// sends their [`NotificationEvent`]s to `events`, each converted to `E` on the worker. Only signals from the
    /// current owner of `org.freedesktop.Notifications` count. No server needs to be running yet. Every
    /// notification carries `identity`.
    ///
    /// An `ActivationToken` is paired with the next click of the same id; one arriving up to 50 ms after the
    /// click still joins it, and after that the click is sent without a token.
    ///
    /// # Errors
    /// What [`Connection::signals`] returns; [`DbusError::Io`] when the worker thread cannot start.
    pub fn new<E>(
        c: &Connection,
        identity: &AppIdentity,
        events: Sender<E>,
    ) -> Result<Self, DbusError>
    where
        E: From<NotificationEvent> + Send + 'static,
    {
        Self::with_clock(c, identity, events, system_clock())
    }

    /// [`Notifications::new`] with the clock the click grace is measured by.
    pub(crate) fn with_clock<E>(
        c: &Connection,
        identity: &AppIdentity,
        events: Sender<E>,
        clock: Clock,
    ) -> Result<Self, DbusError>
    where
        E: From<NotificationEvent> + Send + 'static,
    {
        // One channel for the server's signals and its owner's changes: the reader thread fills it in the order
        // the bus sent them, so a change comes before the new owner's first signal.
        // Unbounded, but only signals are held to `SIGNAL_QUEUE`: a flood of signals is dropped (with the
        // other subscriptions' warning), and never takes the room an owner change needs. Owner changes are
        // rare and come only from the bus.
        let (incoming_tx, incoming) = unbounded();
        let signal_tx = incoming_tx.clone();
        let click_label = identity.click_label.clone();
        c.subscribe(
            MatchRule::new().sender(NAME).path(PATH).interface(NAME),
            Box::new(move |m: &Message| {
                read_signal(m, &click_label).map_or(Delivery::Delivered, |s| {
                    deliver(&signal_tx, Incoming::Signal(s))
                })
            }),
        )?;
        c.subscribe(
            owner_rule(NAME),
            Box::new(move |m: &Message| match m.body.as_slice() {
                [Value::Str(_), Value::Str(old), Value::Str(new)] if old != new => {
                    match incoming_tx.send(Incoming::OwnerChanged) {
                        Ok(()) => Delivery::Delivered,
                        Err(_) => Delivery::Closed,
                    }
                }
                _ => Delivery::Delivered,
            }),
        )?;
        let (stop, stopped) = bounded(0);
        thread::Builder::new()
            .name("dbus-notify".into())
            .spawn(move || pair_signals(&incoming, &stopped, &events, &clock))?;
        Ok(Self {
            conn: c.clone(),
            identity: identity.clone(),
            _stop: stop,
        })
    }

    /// The server's capabilities (`GetCapabilities`), such as `actions` and `body-markup`. Blocks up to 5 s.
    ///
    /// # Errors
    /// What [`Connection::call`] returns (`ServiceUnknown` when no server runs); [`DbusError::Malformed`] for a
    /// reply that is not a list of strings.
    pub fn capabilities(&self) -> Result<Vec<String>, DbusError> {
        let reply = self.call("GetCapabilities", "", Vec::new())?;
        match reply.body.first() {
            Some(Value::Array(_, items)) => items
                .iter()
                .map(|v| match v {
                    Value::Str(s) => Ok(s.clone()),
                    _ => Err(DbusError::Malformed("a capability that is not a string")),
                })
                .collect(),
            _ => Err(DbusError::Malformed(
                "a GetCapabilities reply without its list",
            )),
        }
    }

    /// Whether the server parses bodies as markup: its capabilities list `body-markup`. Blocks up to 5 s.
    ///
    /// # Errors
    /// What [`Notifications::capabilities`] returns.
    pub fn body_markup(&self) -> Result<bool, DbusError> {
        Ok(self.capabilities()?.iter().any(|c| c == BODY_MARKUP))
    }

    /// Shows `n` as a new notification and returns its id. It carries the identity's name and notification icon,
    /// the default action labelled with its click label (actions `["default", label]`), and the hints
    /// `desktop-entry` (the identity's) and `urgency`; the server decides when it expires. Blocks up to 5 s.
    ///
    /// # Errors
    /// What [`Connection::call`] returns (`ServiceUnknown` when no server runs; [`DbusError::InvalidValue`] for
    /// text holding NUL); [`DbusError::Malformed`] for a reply without an id.
    pub fn notify(&self, n: &Notification) -> Result<u32, DbusError> {
        let hints = Value::Dict(
            Signature::fixed("s"),
            Signature::fixed("v"),
            vec![
                (
                    Value::Str("desktop-entry".to_owned()),
                    Value::Variant(Box::new(Value::Str(self.identity.desktop_entry.clone()))),
                ),
                (
                    Value::Str("urgency".to_owned()),
                    Value::Variant(Box::new(Value::Byte(n.urgency.min(MAX_URGENCY)))),
                ),
            ],
        );
        let body = vec![
            Value::Str(self.identity.name.clone()),
            Value::U32(0), // replaces_id: always a new notification
            Value::Str(self.identity.notification_icon.clone()),
            Value::Str(n.summary.clone()),
            Value::Str(n.body.clone()),
            strings(&[DEFAULT_ACTION, self.identity.click_label.as_str()]),
            hints,
            Value::I32(-1), // expire_timeout: the server's default
        ];
        let reply = self.call("Notify", "susssasa{sv}i", body)?;
        match reply.body.first() {
            Some(Value::U32(id)) => Ok(*id),
            _ => Err(DbusError::Malformed("a Notify reply without its id")),
        }
    }

    /// Closes the notification `id` (`CloseNotification`). Blocks up to 5 s.
    ///
    /// # Errors
    /// What [`Connection::call`] returns.
    pub fn close(&self, id: u32) -> Result<(), DbusError> {
        self.call("CloseNotification", "u", vec![Value::U32(id)])
            .map(|_| ())
    }

    /// Calls the server's method `member` with `body` of signature `sig`.
    fn call(
        &self,
        member: &str,
        sig: &'static str,
        body: Vec<Value>,
    ) -> Result<Message, DbusError> {
        let mut m = Message::method_call(PATH, member);
        m.destination = Some(NAME.to_owned());
        m.interface = Some(NAME.to_owned());
        m.signature = Signature::fixed(sig);
        m.body = body;
        self.conn.call(m, CALL_TIMEOUT)
    }
}

/// Whether a notification server is present: one owns `org.freedesktop.Notifications`, or the bus can start one on
/// demand (daemons such as dunst and mako own the name only once called). A failed `NameHasOwner` is logged and
/// counts as no owner. Blocks for its bus calls (up to 5 s each against a hung bus).
///
/// # Errors
/// What [`list_activatable_names`] returns, when no server owns the name.
pub fn notification_server_present(c: &Connection) -> Result<bool, DbusError> {
    match name_has_owner(c, NAME) {
        Ok(true) => return Ok(true),
        Ok(false) => {}
        Err(e) => tracing::debug!(error = %e, name = NAME, "NameHasOwner failed"),
    }
    Ok(list_activatable_names(c)?.iter().any(|n| n == NAME))
}

/// What reaches the worker, in the order the bus sent it.
enum Incoming {
    Signal(ServerSignal),
    OwnerChanged,
}

/// Queues a server signal, unless [`SIGNAL_QUEUE`] of them are waiting.
fn deliver(tx: &Sender<Incoming>, item: Incoming) -> Delivery {
    if tx.len() >= SIGNAL_QUEUE {
        return Delivery::Full;
    }
    match tx.send(item) {
        Ok(()) => Delivery::Delivered,
        Err(_) => Delivery::Closed,
    }
}

/// What one of the server's signals says.
enum ServerSignal {
    Token(u32, String),
    Clicked(u32),
    Closed(u32),
}

/// Reads one of the server's signals; `None` for one of no interest (another action, another member, or
/// arguments that do not match the specification). An action reported by its key `default` or by `click_label`
/// is a click.
fn read_signal(msg: &Message, click_label: &str) -> Option<ServerSignal> {
    match (msg.member.as_deref()?, msg.body.as_slice()) {
        ("ActivationToken", [Value::U32(id), Value::Str(token)]) => {
            Some(ServerSignal::Token(*id, token.clone()))
        }
        ("ActionInvoked", [Value::U32(id), Value::Str(key)])
            if key == DEFAULT_ACTION || key == click_label =>
        {
            Some(ServerSignal::Clicked(*id))
        }
        ("NotificationClosed", [Value::U32(id), Value::U32(_reason)]) => {
            Some(ServerSignal::Closed(*id))
        }
        (member, _) => {
            tracing::trace!(member, "ignoring a notification server signal");
            None
        }
    }
}

/// The worker: pairs tokens with clicks and sends the events, until `stop` is dropped, the connection ends, or
/// nobody receives the events.
fn pair_signals<E: From<NotificationEvent>>(
    signals: &Receiver<Incoming>,
    stop: &Receiver<()>,
    events: &Sender<E>,
    clock: &Clock,
) {
    let mut pairing: Pairing<u32, u32> = Pairing::new(None, CLICK_GRACE);
    loop {
        let timer = pairing
            .deadline()
            .map_or_else(never, |d| after(d.saturating_duration_since(clock())));
        let incoming = select! {
            recv(signals) -> item => match item {
                Ok(item) => Some(item),
                Err(_) => return,
            },
            recv(stop) -> _ => return,
            recv(timer) -> _ => None,
        };
        let now: Instant = clock();
        // A click whose grace has passed goes first: a token arriving now is too late for it.
        let mut ready: Vec<NotificationEvent> =
            pairing.expire(now).into_iter().map(clicked).collect();
        let signal = match incoming {
            Some(Incoming::Signal(signal)) => Some(signal),
            Some(Incoming::OwnerChanged) => {
                // The old server's tokens and half-paired clicks mean nothing to the new one.
                pairing = Pairing::new(None, CLICK_GRACE);
                ready.push(NotificationEvent::ServerChanged);
                None
            }
            None => None,
        };
        match signal {
            Some(ServerSignal::Token(id, token)) => {
                ready.extend(pairing.token(id, &token, now).map(clicked));
            }
            Some(ServerSignal::Clicked(id)) => {
                ready.extend(pairing.action(id, id, now).into_iter().map(clicked));
            }
            Some(ServerSignal::Closed(id)) => {
                ready.extend(pairing.forget(&id).map(clicked));
                ready.push(NotificationEvent::Closed { id });
            }
            None => {}
        }
        for event in ready {
            if events.send(E::from(event)).is_err() {
                return;
            }
        }
    }
}

fn clicked((id, token): (u32, Option<String>)) -> NotificationEvent {
    NotificationEvent::Clicked { id, token }
}

/// An `as` value.
fn strings(items: &[&str]) -> Value {
    Value::Array(
        Signature::fixed("s"),
        items.iter().map(|s| Value::Str((*s).to_owned())).collect(),
    )
}

#[cfg(test)]
mod tests;
