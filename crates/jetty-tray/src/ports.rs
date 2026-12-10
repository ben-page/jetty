//! The ports the service drives: the notification service, the tray icon, the settings file, the hints record and
//! the record of the notifications on screen. They speak the tray's own types (`model.rs`). Their implementations on
//! Jetty's own D-Bus client are in `dbus.rs`; the binary supplies the settings writer and the hints and shown stores.

use crossbeam_channel::Receiver;

use crate::model::{Notification, NotificationEvent, Shown, TrayModel};
use crate::{Hints, TrayError};

/// The notification service.
///
/// Contract: each call may block (a bus call, up to seconds against a hung server); the service makes them on its
/// own worker thread, one at a time, in the order it decided them.
pub trait Notifier: Send {
    /// Whether the service parses notification bodies as markup (so they must be escaped).
    ///
    /// # Errors
    /// The call failed (no server, a timeout, a bad reply).
    fn body_markup(&self) -> Result<bool, TrayError>;

    /// Shows `n` and returns the id it was given and the server that gave it.
    ///
    /// # Errors
    /// The call failed.
    fn notify(&self, n: &Notification) -> Result<Shown, TrayError>;

    /// Closes the notification `id` at `server`, the one that gave the id ([`Shown`]); never at another server,
    /// whose notification of the same number it would close.
    ///
    /// # Errors
    /// The call failed (that server has gone, for one).
    fn close(&self, id: u32, server: &str) -> Result<(), TrayError>;
}

/// A notification client as the service takes it: the [`Notifier`], the receiving end of the events its
/// subscription to the server's signals reports, and the server that answered for the notification service when
/// that subscription started.
///
/// The service listens to `events` only while the client is its current one. When it retires the client
/// (notifications switched off), it drops `events` at once, so the old client's events never reach it again,
/// although its last calls (the closes) may still be going out.
pub struct NotificationClient<N> {
    /// The calls to the server.
    pub notifier: N,
    /// What the server reports to this client.
    pub events: Receiver<NotificationEvent>,
    /// The server that answered for the notification service when the subscription started (`None`: none); every
    /// later one comes on `events` as [`NotificationEvent::ServerChanged`].
    pub owner: Option<String>,
}

impl<N> NotificationClient<N> {
    /// The same client with its notifier replaced by `f(notifier)`; the events and the owner are kept.
    pub fn map_notifier<M>(self, f: impl FnOnce(N) -> M) -> NotificationClient<M> {
        NotificationClient {
            notifier: f(self.notifier),
            events: self.events,
            owner: self.owner,
        }
    }
}

/// The tray icon.
///
/// Contract: as [`Notifier`]: each call may block, and the service makes them on its own worker thread in order.
/// The model holds no icon; the implementation adds its artwork.
pub trait TrayIcon: Send {
    /// Shows `m`.
    ///
    /// # Errors
    /// The model is invalid or the host could not be told.
    fn set(&self, m: TrayModel) -> Result<(), TrayError>;

    /// Hides the icon until the helper restarts.
    ///
    /// # Errors
    /// The bus call failed.
    fn hide(&self) -> Result<(), TrayError>;
}

/// Changes the settings file.
///
/// Contract: called on the service's thread; it replaces a small local file and returns.
pub trait ConfigWriter: Send {
    /// Turns the tray icon off for good (`[tray] enabled = false`).
    ///
    /// # Errors
    /// The file could not be read or written.
    fn hide_permanently(&self) -> Result<(), TrayError>;
}

/// Records the hints given.
///
/// Contract: called on the service's thread; it replaces a small local file and returns.
pub trait HintStore: Send {
    /// Records `hints` as the hints given so far.
    ///
    /// # Errors
    /// The record could not be written.
    fn save(&self, hints: Hints) -> Result<(), TrayError>;
}

/// Keeps the record of the notifications on screen ([`ShownRecord`](crate::ShownRecord)), so a helper that ended
/// abnormally leaves the next one the ids to close.
///
/// Contract: `load` is called where the record is made, `save` on the thread of the notifier call (the notification
/// worker's) or the [`ShownRecord::forget`](crate::ShownRecord::forget) that changed it, one call at a time (under
/// the record's lock); each reads or replaces a few small local files and returns. Helpers may overlap (a server
/// handover): a store never erases what another live helper recorded.
pub trait ShownStore: Send {
    /// The notifications that helpers no longer running left recorded, each its id and the server that gave it,
    /// oldest first, now this helper's own record; empty when there are none or they cannot be read.
    fn load(&self) -> Vec<(u32, String)>;

    /// Records `shown` (oldest first) as this helper's notifications on screen.
    ///
    /// # Errors
    /// The record could not be written.
    fn save(&self, shown: &[(u32, String)]) -> Result<(), TrayError>;
}

/// Starts the tray icon or the notification client on demand (the bus lives in the composition root).
///
/// Contract: called on the service's thread; it may block for a bus call. `None` (logged by the starter) when it
/// could not start.
pub trait Starter<T> {
    /// A new `T`, or `None` if it could not start.
    fn start(&self) -> Option<T>;
}

#[cfg(test)]
mod tests {
    use super::NotificationClient;

    #[test]
    fn map_notifier_replaces_the_notifier_and_keeps_the_rest() {
        let (tx, events) = crossbeam_channel::bounded(1);
        let client = NotificationClient {
            notifier: 2,
            events,
            owner: Some(":1.4".to_string()),
        };
        let mapped = client.map_notifier(|n| n * 10);
        assert_eq!(mapped.notifier, 20);
        assert_eq!(mapped.owner.as_deref(), Some(":1.4"));
        tx.send(crate::model::NotificationEvent::ServerChanged { owner: None })
            .unwrap();
        assert!(
            mapped.events.try_recv().is_ok(),
            "the events channel is the same"
        );
    }
}
