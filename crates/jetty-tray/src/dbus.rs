//! The service's ports on Jetty's own D-Bus client, and the one place where the tray's types meet `jetty-dbus`'s:
//! [`Notifications`] as the [`Notifier`], a [`StatusNotifier`] with the helper's icon artwork as the [`TrayIcon`]
//! ([`SniTray`]), and the conversions between the two crates' models, events and pixel formats (the tray's RGBA,
//! the item's ARGB32 in network byte order).
//!
//! The events convert on `jetty-dbus`'s own threads as they are sent (`From`), so they keep the order in which
//! the bus delivered them.

use crossbeam_channel::{Receiver, Sender};
use jetty_dbus::{AppIdentity, Connection, MenuItem, Notifications, StatusNotifier};

use crate::TrayError;
use crate::model::{MenuEntry, Notification, NotificationEvent, Shown, TrayEvent, TrayModel};
use crate::ports::{NotificationClient, Notifier, TrayIcon};

impl Notifier for Notifications {
    fn body_markup(&self) -> Result<bool, TrayError> {
        Ok(Notifications::body_markup(self)?)
    }

    fn notify(&self, n: &Notification) -> Result<Shown, TrayError> {
        let n = jetty_dbus::Notification {
            summary: n.summary.clone(),
            body: n.body.clone(),
            urgency: n.urgency,
        };
        let jetty_dbus::Shown { id, server } = Notifications::notify(self, &n)?;
        Ok(Shown { id, server })
    }

    fn close(&self, id: u32, server: &str) -> Result<(), TrayError> {
        Ok(Notifications::close(self, id, server)?)
    }
}

impl NotificationClient<Notifications> {
    /// The client of `notifier`, whose events (converted by `From`) arrive on `events`: it starts from the server
    /// that owned the notification service's name when `notifier` subscribed.
    pub fn new(notifier: Notifications, events: Receiver<NotificationEvent>) -> Self {
        Self {
            owner: notifier.owner_at_start().map(str::to_owned),
            notifier,
            events,
        }
    }
}

impl From<jetty_dbus::NotificationEvent> for NotificationEvent {
    fn from(e: jetty_dbus::NotificationEvent) -> Self {
        match e {
            jetty_dbus::NotificationEvent::Clicked { id, token } => Self::Clicked { id, token },
            jetty_dbus::NotificationEvent::Closed { id } => Self::Closed { id },
            jetty_dbus::NotificationEvent::ServerChanged { owner } => Self::ServerChanged { owner },
        }
    }
}

impl From<jetty_dbus::TrayEvent> for TrayEvent {
    fn from(e: jetty_dbus::TrayEvent) -> Self {
        match e {
            jetty_dbus::TrayEvent::Activated { token } => Self::Activated { token },
            jetty_dbus::TrayEvent::Menu { id, token } => Self::Menu { id, token },
        }
    }
}

/// The tray item with the icon as pixmaps, for hosts that cannot find the identity's tray icon in the icon theme.
#[derive(Debug)]
pub struct SniTray {
    item: StatusNotifier,
    /// The icons in the item's pixel format, converted once.
    icons: Vec<(u32, Vec<u8>)>,
}

impl SniTray {
    /// Starts the tray item as `identity`, showing `model`, and sends its events to `events`. Every model it shows
    /// carries `icons`: each a side in pixels and side × side RGBA pixels (4 bytes each, R G B A), row by row.
    /// Blocks for the item's bus calls ([`StatusNotifier::start`]).
    ///
    /// # Errors
    /// What [`StatusNotifier::start`] returns.
    pub fn start(
        bus: &Connection,
        identity: &AppIdentity,
        icons: &[(u32, Vec<u8>)],
        model: TrayModel,
        events: Sender<TrayEvent>,
    ) -> Result<Self, TrayError> {
        let icons = argb_icons(icons);
        let item = StatusNotifier::start(bus, identity, item_model(model, &icons), events)?;
        Ok(Self { item, icons })
    }
}

impl TrayIcon for SniTray {
    fn set(&self, m: TrayModel) -> Result<(), TrayError> {
        Ok(self.item.set(item_model(m, &self.icons))?)
    }

    fn hide(&self) -> Result<(), TrayError> {
        Ok(self.item.hide()?)
    }
}

/// The item's model for `m`, with `icons` (in the item's pixel format already) as its pixmaps.
fn item_model(m: TrayModel, icons: &[(u32, Vec<u8>)]) -> jetty_dbus::TrayModel {
    jetty_dbus::TrayModel {
        tooltip: m.tooltip,
        attention: m.attention,
        badge: argb_bytes(&m.badge),
        badge_size: m.badge_size,
        icon_pixmaps: icons.to_vec(),
        menu: m.menu.into_iter().map(menu_item).collect(),
    }
}

/// The item's menu entry for `e`, ids kept.
fn menu_item(e: MenuEntry) -> MenuItem {
    match e {
        MenuEntry::Action { id, label, enabled } => MenuItem::Action { id, label, enabled },
        MenuEntry::Submenu { id, label, items } => MenuItem::Submenu {
            id,
            label,
            items: items.into_iter().map(menu_item).collect(),
        },
        MenuEntry::Separator { id } => MenuItem::Separator { id },
    }
}

/// `icons` (RGBA) in the item's pixel format.
fn argb_icons(icons: &[(u32, Vec<u8>)]) -> Vec<(u32, Vec<u8>)> {
    icons
        .iter()
        .map(|(side, rgba)| (*side, argb_bytes(rgba)))
        .collect()
}

/// RGBA pixels (R G B A) as the item's ARGB32 in network byte order (A R G B). Bytes after the last whole pixel
/// pass through unchanged, so a malformed pixmap stays malformed and the item refuses it.
fn argb_bytes(rgba: &[u8]) -> Vec<u8> {
    let (pixels, rest) = rgba.as_chunks::<4>();
    pixels
        .iter()
        .flat_map(|&[r, g, b, a]| [a, r, g, b])
        .chain(rest.iter().copied())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_badge_cap_is_the_tray_items_pixmap_cap() {
        assert_eq!(crate::badge::MAX_BADGE_SIDE, jetty_dbus::MAX_PIXMAP_SIZE);
    }

    #[test]
    fn the_menu_id_cap_is_the_menus() {
        assert_eq!(crate::menu::ids::MAX, jetty_dbus::MAX_MENU_ID);
    }

    #[test]
    fn the_model_converts_to_the_items_pixel_order() {
        // 2 × 2 RGBA pixels, row by row.
        let rgba: Vec<u8> = (1..=16).collect();
        let model = TrayModel {
            tooltip: "tip".into(),
            attention: true,
            badge: rgba.clone(),
            badge_size: 2,
            menu: vec![
                MenuEntry::Submenu {
                    id: 7,
                    label: "sub".into(),
                    items: vec![MenuEntry::Action {
                        id: 1,
                        label: "act".into(),
                        enabled: false,
                    }],
                },
                MenuEntry::Separator { id: 8 },
            ],
        };
        let icons = argb_icons(&[(1, vec![10, 20, 30, 40]), (2, rgba)]);
        let item = item_model(model, &icons);
        // ARGB32 in network byte order: A R G B per pixel.
        let argb = vec![4, 1, 2, 3, 8, 5, 6, 7, 12, 9, 10, 11, 16, 13, 14, 15];
        assert_eq!(item.badge, argb);
        assert_eq!(item.badge_size, 2);
        assert_eq!(item.icon_pixmaps, [(1, vec![40, 10, 20, 30]), (2, argb)]);
        assert_eq!(item.tooltip, "tip");
        assert!(item.attention);
        assert_eq!(
            item.menu,
            [
                jetty_dbus::MenuItem::Submenu {
                    id: 7,
                    label: "sub".into(),
                    items: vec![jetty_dbus::MenuItem::Action {
                        id: 1,
                        label: "act".into(),
                        enabled: false,
                    }],
                },
                jetty_dbus::MenuItem::Separator { id: 8 },
            ]
        );
        // Bytes that are not whole pixels pass through unchanged, for the item to refuse.
        assert_eq!(argb_bytes(&[1, 2, 3, 4, 5]), [4, 1, 2, 3, 5]);
    }
}
