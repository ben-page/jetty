//! The tray icon: a KDE/freedesktop status notifier item (`org.kde.StatusNotifierItem`) with a dbusmenu menu.
//!
//! [`StatusNotifier::start`] owns the bus name `org.kde.StatusNotifierItem-<pid>-1`, exports the item at
//! `/StatusNotifierItem` and its menu at `/MenuBar` ([`crate::dbusmenu`]), and registers the item with the
//! `org.kde.StatusNotifierWatcher`: at start, and again whenever the watcher's name gets a new owner (the tray
//! host restarted). [`StatusNotifier::set`] changes what the item shows and emits one change signal per changed
//! part. A click on the icon (`Activate`) or on a menu action is a [`TrayEvent`]. The item's `Id`, `Title` and
//! icon name are the caller's [`AppIdentity`]. [`tray_host_present`] asks the watcher whether a host shows items.
//!
//! Activation tokens: a host may call `ProvideXdgActivationToken` just before `Activate` or a menu `Event`
//! (Plasma does before `Activate`). A token provided at most 100 ms before the event goes with it; otherwise the
//! event carries no token. Events are never held back waiting for one.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded, select};

use self::objects::{Item, ItemObject, MenuObject, Rendered, item_properties};
use crate::bus::OwnerChange;
use crate::conn::bus_method;
use crate::dbusmenu::{DBUSMENU_INTERFACE, MENU_PATH, MenuBar};
use crate::proxy::Proxy;
use crate::token::{Clock, Pairing, system_clock};
use crate::{
    AppIdentity, Connection, DbusError, MenuItem, PROPERTIES_INTERFACE, RequestNameReply, Value,
    name_has_owner, name_owner_changes, release_name, request_name,
};

/// The item's object path.
const ITEM_PATH: &str = "/StatusNotifierItem";
/// The item's interface.
const ITEM_INTERFACE: &str = "org.kde.StatusNotifierItem";
/// The watcher's bus name, which is also its interface's name.
const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
/// The watcher's object.
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
/// The watcher's property saying a host (a panel that shows items) has registered.
const HOST_REGISTERED: &str = "IsStatusNotifierHostRegistered";
/// How long a provided activation token waits for the event it belongs to.
const TOKEN_KEEP: Duration = Duration::from_millis(100);
/// The largest side of a pixmap, in pixels: 128 × 128 × 4 bytes is [`MAX_ARRAY`](crate::MAX_ARRAY), the most one
/// `ay` may hold.
pub const MAX_PIXMAP_SIZE: u32 = 128;
/// The most pixmap bytes one model may carry (icons and badge together), which keeps `GetAll` within a host's
/// decode budget: the 22, 24 and 32 px icons and a 32 px badge take about 12 KiB.
pub(crate) const MAX_PIXMAP_BYTES: usize = 96 * 1024;
/// How long a call to the watcher may take.
const WATCHER_TIMEOUT: Duration = Duration::from_secs(5);
/// Calls to the watcher's own interface.
const WATCHER: Proxy = Proxy {
    destination: WATCHER_NAME,
    path: WATCHER_PATH,
    interface: WATCHER_NAME,
    timeout: WATCHER_TIMEOUT,
};
/// Calls to the watcher's properties.
const WATCHER_PROPERTIES: Proxy = Proxy {
    destination: WATCHER_NAME,
    path: WATCHER_PATH,
    interface: PROPERTIES_INTERFACE,
    timeout: WATCHER_TIMEOUT,
};

/// What the tray item shows.
///
/// Its fields are public so callers build it as a literal; it is not `#[non_exhaustive]` for that reason.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayModel {
    /// The tooltip's title (the tooltip has no other text).
    pub tooltip: String,
    /// Whether the item asks for attention (`Status` `NeedsAttention`; otherwise `Active`).
    pub attention: bool,
    /// The overlay drawn over the icon (`OverlayIconPixmap`): `badge_size` × `badge_size` ARGB32 pixels in network
    /// byte order (4 bytes each, A R G B), row by row; empty for none.
    pub badge: Vec<u8>,
    /// The overlay's side in pixels; ignored when `badge` is empty.
    pub badge_size: u32,
    /// The icon as pixmaps (`IconPixmap`), for hosts that cannot find the identity's tray icon in the icon theme:
    /// each a side in pixels and side × side ARGB32 pixels in network byte order.
    pub icon_pixmaps: Vec<(u32, Vec<u8>)>,
    /// The menu.
    pub menu: Vec<MenuItem>,
}

/// What the user did with the tray item.
///
/// Not `#[non_exhaustive]`: a new kind of event must reach every caller's conversion as a compile error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayEvent {
    /// The icon was clicked (`Activate`).
    Activated {
        /// The XDG activation token the host provided for the click, if any.
        token: Option<String>,
    },
    /// An enabled menu action was clicked.
    Menu {
        /// The action's id ([`MenuItem::Action`]).
        id: u32,
        /// The XDG activation token the host provided for the click, if any.
        token: Option<String>,
    },
}

/// A running tray item. Dropping it releases its bus name and removes its objects.
#[derive(Debug)]
pub struct StatusNotifier {
    conn: Connection,
    name: String,
    identity: AppIdentity,
    item: Arc<Mutex<Item>>,
    /// Whether the item is shown (owns its name). Held across the bus calls that show, hide or register it, so
    /// those never interleave.
    shown: Arc<Mutex<bool>>,
    /// Dropped with `self`, which ends the thread that watches the watcher.
    _stop: Sender<()>,
}

impl StatusNotifier {
    /// Starts the item as `identity`, showing `model`, and sends its [`TrayEvent`]s to `events`, each converted to
    /// `E` on the bus's dispatch thread (events that do not fit in a full channel are dropped with a warning: that
    /// thread never waits). `E::from` runs on that thread, so it must be cheap and must not block: every bus
    /// message waits behind it. Registers with the watcher if one runs; if none does, the item registers when
    /// one appears.
    ///
    /// Blocks for its bus calls: the name requests (up to 10 s each) and the registration (up to 5 s).
    ///
    /// # Errors
    /// [`DbusError::InvalidValue`] for an invalid model (see [`StatusNotifier::set`]);
    /// [`DbusError::PathInUse`] when another item runs on this connection; [`DbusError::NameTaken`] when another
    /// connection owns the item's name; what [`Connection::call`] returns for the bus calls; [`DbusError::Io`]
    /// when the watching thread cannot start.
    pub fn start<E>(
        c: &Connection,
        identity: &AppIdentity,
        model: TrayModel,
        events: Sender<E>,
    ) -> Result<Self, DbusError>
    where
        E: From<TrayEvent> + Send + 'static,
    {
        Self::start_with_clock(c, identity, model, events, system_clock())
    }

    /// [`StatusNotifier::start`] with the clock the token window is measured by.
    pub(crate) fn start_with_clock<E>(
        c: &Connection,
        identity: &AppIdentity,
        model: TrayModel,
        events: Sender<E>,
        clock: Clock,
    ) -> Result<Self, DbusError>
    where
        E: From<TrayEvent> + Send + 'static,
    {
        let rendered = Rendered::of(&model, identity)?;
        let item = Arc::new(Mutex::new(Item {
            props: item_properties(&rendered, identity),
            menu: MenuBar::new(model.menu, rendered.menu),
            pairing: Pairing::new(Some(TOKEN_KEEP), Duration::ZERO),
            events: Box::new(move |event| {
                events.try_send(E::from(event)).map_err(|e| match e {
                    TrySendError::Full(_) => TrySendError::Full(()),
                    TrySendError::Disconnected(_) => TrySendError::Disconnected(()),
                })
            }),
            clock,
        }));
        c.export(ITEM_PATH, Box::new(ItemObject(Arc::clone(&item))))?;
        Self::claim(c, item, identity.clone()).inspect_err(|_| {
            c.unexport(ITEM_PATH);
            c.unexport(MENU_PATH);
        })
    }

    /// The rest of [`StatusNotifier::start`] once the item object is exported: the menu object, the watch on
    /// the watcher's name, the item's name, the first registration and the watching thread.
    fn claim(
        c: &Connection,
        item: Arc<Mutex<Item>>,
        identity: AppIdentity,
    ) -> Result<Self, DbusError> {
        let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
        c.export(MENU_PATH, Box::new(MenuObject(Arc::clone(&item))))?;
        // Watched before the first registration, so a watcher appearing in between is not missed.
        let watcher_changes = name_owner_changes(c, WATCHER_NAME)?;
        own_name(c, &name)?;
        register(c, &name);
        let shown = Arc::new(Mutex::new(true));
        let (stop, stopped) = bounded(0);
        let spawned = {
            let (c, name, shown) = (c.clone(), name.clone(), Arc::clone(&shown));
            thread::Builder::new()
                .name("dbus-sni".into())
                .spawn(move || watch_the_watcher(&c, &name, &shown, &watcher_changes, &stopped))
        };
        if let Err(e) = spawned {
            release_without_reply(c, &name);
            return Err(DbusError::Io(e));
        }
        Ok(Self {
            conn: c.clone(),
            name,
            identity,
            item,
            shown,
            _stop: stop,
        })
    }

    /// Shows `model`. Emits `NewStatus`, `NewToolTip`, `NewIcon` (with `NewAttentionIcon`) and `NewOverlayIcon` for
    /// the parts that changed, and `LayoutUpdated` with a new revision when the menu changed; nothing for an
    /// unchanged model.
    ///
    /// # Errors
    /// [`DbusError::InvalidValue`], with nothing changed, when a pixmap's side is 0 or above 128 or its bytes are
    /// not side × side × 4, the pixmaps hold more than 96 KiB together, the item's properties (`GetAll`) or the
    /// menu's layout (`GetLayout`) would not fit in one message, or the menu is invalid (an item id of 0 or
    /// above [`crate::MAX_MENU_ID`], two items with one id, more than 1024 items, nesting deeper than 8); what
    /// [`Connection::emit`] returns.
    pub fn set(&self, model: TrayModel) -> Result<(), DbusError> {
        let Rendered {
            status,
            tooltip,
            icon,
            overlay,
            menu,
        } = Rendered::of(&model, &self.identity)?;
        let (signals, revision) = {
            let mut item = lock(&self.item);
            let mut signals: Vec<(&str, &str, Vec<Value>)> = Vec::new();
            if item
                .props
                .set(ITEM_INTERFACE, "Status", Value::Str(status.to_owned()))
            {
                signals.push(("NewStatus", "s", vec![Value::Str(status.to_owned())]));
            }
            if item.props.set(ITEM_INTERFACE, "ToolTip", tooltip) {
                signals.push(("NewToolTip", "", Vec::new()));
            }
            // The attention icon is the normal icon: both change together.
            let attention = item
                .props
                .set(ITEM_INTERFACE, "AttentionIconPixmap", icon.clone());
            if item.props.set(ITEM_INTERFACE, "IconPixmap", icon) {
                signals.push(("NewIcon", "", Vec::new()));
            }
            if attention {
                signals.push(("NewAttentionIcon", "", Vec::new()));
            }
            if item.props.set(ITEM_INTERFACE, "OverlayIconPixmap", overlay) {
                signals.push(("NewOverlayIcon", "", Vec::new()));
            }
            (signals, item.menu.replace(model.menu, menu))
        };
        for (member, sig, body) in signals {
            self.conn
                .emit(ITEM_PATH, ITEM_INTERFACE, member, sig, body)?;
        }
        if let Some(revision) = revision {
            self.conn.emit(
                MENU_PATH,
                DBUSMENU_INTERFACE,
                "LayoutUpdated",
                "ui",
                vec![Value::U32(revision), Value::I32(0)],
            )?;
        }
        Ok(())
    }

    /// Hides the icon: releases the item's name, so the watcher drops the item, until [`StatusNotifier::show`].
    /// The objects stay exported (a host that still calls them is answered) and `set` keeps working. Does nothing
    /// when hidden. Blocks for `ReleaseName`, and behind a registration in progress.
    ///
    /// # Errors
    /// What [`Connection::call`] returns for `ReleaseName`.
    pub fn hide(&self) -> Result<(), DbusError> {
        let mut shown = lock(&self.shown);
        if *shown {
            release_name(&self.conn, &self.name)?;
            *shown = false;
        }
        Ok(())
    }

    /// Shows the icon again: re-requests the item's name and registers with the watcher. Does nothing when
    /// shown. Blocks for those calls, and behind a registration in progress.
    ///
    /// # Errors
    /// [`DbusError::NameTaken`] when another connection took the name meanwhile; what [`Connection::call`]
    /// returns for `RequestName`.
    pub fn show(&self) -> Result<(), DbusError> {
        let mut shown = lock(&self.shown);
        if !*shown {
            own_name(&self.conn, &self.name)?;
            *shown = true;
            register(&self.conn, &self.name);
        }
        Ok(())
    }
}

impl Drop for StatusNotifier {
    fn drop(&mut self) {
        self.conn.unexport(ITEM_PATH);
        self.conn.unexport(MENU_PATH);
        // Never wait for the lock: only the watching thread can hold it now (`hide` and `show` borrow `self`),
        // and only while it registers a shown item, for up to the registration's timeout. Marked hidden, the
        // thread does not register again before it sees `stop`.
        let shown = match self.shown.try_lock() {
            Ok(mut shown) => std::mem::replace(&mut *shown, false),
            Err(TryLockError::WouldBlock) => true,
            Err(TryLockError::Poisoned(shown)) => {
                std::mem::replace(&mut *shown.into_inner(), false)
            }
        };
        if shown {
            release_without_reply(&self.conn, &self.name);
        }
    }
}

/// Whether a tray host is present: a `StatusNotifierWatcher` owns its name and says a host (a panel that shows
/// items) has registered with it (`IsStatusNotifierHostRegistered`). Blocks for its bus calls (up to 5 s each
/// against a hung peer).
///
/// # Errors
/// What [`Connection::call`] returns (a watcher that does not answer the property among them);
/// [`DbusError::Malformed`] for a reply that is not a boolean.
pub fn tray_host_present(c: &Connection) -> Result<bool, DbusError> {
    if !name_has_owner(c, WATCHER_NAME)? {
        return Ok(false);
    }
    let reply = WATCHER_PROPERTIES.call(
        c,
        "Get",
        "ss",
        vec![
            Value::Str(WATCHER_NAME.to_owned()),
            Value::Str(HOST_REGISTERED.to_owned()),
        ],
    )?;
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

/// Takes the item's name.
fn own_name(c: &Connection, name: &str) -> Result<(), DbusError> {
    match request_name(c, name)? {
        RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner => Ok(()),
        _ => Err(DbusError::NameTaken(name.to_owned())),
    }
}

/// Gives up `name` without waiting for the bus's answer (from `drop`, which must not block).
fn release_without_reply(c: &Connection, name: &str) {
    let mut release = bus_method("ReleaseName", vec![Value::Str(name.to_owned())]);
    release.no_reply = true;
    if let Err(e) = c.send(release) {
        tracing::debug!(error = %e, "cannot release the tray item's name");
    }
}

/// Registers the item `name` with the watcher. A failure is not an error: no tray host runs yet, and the item
/// registers when one appears.
fn register(c: &Connection, name: &str) {
    match WATCHER.call(
        c,
        "RegisterStatusNotifierItem",
        "s",
        vec![Value::Str(name.to_owned())],
    ) {
        Ok(_) => tracing::debug!(name, "registered the tray item with the watcher"),
        Err(e) => tracing::debug!(error = %e, "no StatusNotifierWatcher took the tray item yet"),
    }
}

/// Registers the item `name` with the watcher when the item is shown. Called when the watcher's name gets a new
/// owner.
fn watcher_appeared(c: &Connection, name: &str, shown: &Mutex<bool>) {
    let shown = lock(shown);
    if *shown {
        register(c, name);
    }
}

/// The watching thread: registers again each time the watcher's name gets a new owner, until `stop` is dropped
/// or the connection ends.
fn watch_the_watcher(
    c: &Connection,
    name: &str,
    shown: &Mutex<bool>,
    changes: &Receiver<OwnerChange>,
    stop: &Receiver<()>,
) {
    loop {
        select! {
            recv(changes) -> change => match change {
                Ok((_, Some(_))) => watcher_appeared(c, name, shown),
                Ok((_, None)) => tracing::debug!("the StatusNotifierWatcher went away"),
                Err(_) => return,
            },
            recv(stop) -> _ => return,
        }
    }
}

/// Locks `m`, recovering the data if a holder panicked (every critical section here leaves it consistent).
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

mod objects;

#[cfg(test)]
mod tests;
