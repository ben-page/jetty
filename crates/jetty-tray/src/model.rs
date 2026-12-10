//! The tray's own vocabulary: what the service asks the desktop to show (a [`Notification`], a [`TrayModel`] with
//! its [`MenuEntry`]s) and what the desktop reports back ([`NotificationEvent`], [`TrayEvent`]). The ports speak it;
//! an adapter converts it to its platform's types (`dbus.rs` for the freedesktop services).

/// One notification to show.
///
/// Its fields are public so callers build it as a literal; it is not `#[non_exhaustive]` for that reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    /// The summary (the title line): plain text.
    pub summary: String,
    /// The body, escaped already when the notification service parses bodies as markup.
    pub body: String,
    /// The urgency: 0 low, 1 normal, 2 critical; anything higher counts as critical.
    pub urgency: u8,
    /// When it goes away by itself.
    pub expiry: Expiry,
}

/// When a notification goes away by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expiry {
    /// When the notification service decides: a popup of a few seconds on most desktops.
    ServiceDefault,
    /// Never: it stays until the user dismisses it or the helper withdraws it. Unlike critical urgency, it does not
    /// break through Do Not Disturb.
    Never,
}

/// A notification the service showed: its id and the server that gave it.
///
/// Its fields are public so callers build it as a literal; it is not `#[non_exhaustive]` for that reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// The notification's id, as that server numbers them: another server may give the same number to another
    /// notification.
    pub id: u32,
    /// The server that answered, by a name no other server ever has (on D-Bus, its unique bus name).
    pub server: String,
}

/// What the notification service reports about the notifications.
///
/// A service that broadcasts its reports reports other applications' notifications too: an id the service did not
/// give the helper means nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotificationEvent {
    /// The user clicked the notification (or its button).
    Clicked {
        /// The notification's id.
        id: u32,
        /// The XDG activation token sent for the click, to raise a window with; `None` when none came in time.
        token: Option<String>,
    },
    /// The notification closed: it expired, the user dismissed it, or it was closed by a call.
    Closed {
        /// The notification's id.
        id: u32,
    },
    /// Another notification service took over (it started, was replaced, or went away). Every id the old one
    /// issued means nothing now, and the new one's capabilities may differ. It arrives before anything the new
    /// service reports, and the changes arrive in the order they happened, starting from the client's
    /// [`NotificationClient::owner`](crate::NotificationClient::owner).
    ServerChanged {
        /// The new server ([`Shown::server`] names it in its answers); `None` when there is none.
        owner: Option<String>,
    },
}

/// What the tray icon shows.
///
/// Its fields are public so callers build it as a literal; it is not `#[non_exhaustive]` for that reason. The icon
/// itself is artwork the [`TrayIcon`](crate::TrayIcon) implementation adds; the model holds only what the service
/// decides.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayModel {
    /// The tooltip's title (the tooltip has no other text).
    pub tooltip: String,
    /// Whether the icon asks for attention.
    pub attention: bool,
    /// The terminals that need the user: above 0, the icon has the count painted over it (see
    /// [`badge`](crate::badge)).
    pub count: usize,
    /// The menu.
    pub menu: Vec<MenuEntry>,
}

/// One entry of the tray menu. Every entry has a stable id, unique in the menu whatever its kind (see
/// [`menu`](crate::menu)).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MenuEntry {
    /// An entry the user can click; a click is reported with its id. A disabled entry is greyed out and reports
    /// nothing.
    Action {
        /// The entry's id.
        id: u32,
        /// The text shown, as given.
        label: String,
        /// Whether the entry can be clicked.
        enabled: bool,
    },
    /// An entry that opens a submenu.
    Submenu {
        /// The entry's id.
        id: u32,
        /// The text shown.
        label: String,
        /// The submenu's entries.
        items: Vec<MenuEntry>,
    },
    /// A separator line.
    Separator {
        /// The line's id.
        id: u32,
    },
}

/// What the user did with the tray icon.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TrayEvent {
    /// The icon was clicked.
    Activated {
        /// The XDG activation token provided for the click, if any.
        token: Option<String>,
    },
    /// An enabled menu action was clicked.
    Menu {
        /// The action's id ([`MenuEntry::Action`]).
        id: u32,
        /// The XDG activation token provided for the click, if any.
        token: Option<String>,
    },
}
