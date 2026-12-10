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
use crate::badge::{badge_rgba, composite_over};
use crate::model::{
    Expiry, MenuEntry, Notification, NotificationEvent, Shown, TrayEvent, TrayModel,
};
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
            expiry: match n.expiry {
                Expiry::ServiceDefault => jetty_dbus::Expiry::ServerDefault,
                Expiry::Never => jetty_dbus::Expiry::Never,
            },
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

/// The tray item with the icon as pixmaps only (no icon theme name: Plasma draws a named icon in preference to the
/// pixmaps, and never draws the overlay), the needs-you count painted into them.
#[derive(Debug)]
pub struct SniTray {
    item: StatusNotifier,
    /// The icons as given: RGBA, the count is painted into them before they are converted.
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
        let icons = icons.to_vec();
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

/// The item's model for `m`, with `icons` (RGBA) as its pixmaps: while `m.count` is above 0 each has the count's
/// badge, drawn at the icon's own side, composited over it; then all are converted to the item's pixel format.
fn item_model(m: TrayModel, icons: &[(u32, Vec<u8>)]) -> jetty_dbus::TrayModel {
    jetty_dbus::TrayModel {
        tooltip: m.tooltip,
        attention: m.attention,
        icon_pixmaps: icons
            .iter()
            .map(|(side, rgba)| {
                let badge = badge_rgba(m.count, *side);
                (*side, argb_bytes(&composite_over(rgba, &badge)))
            })
            .collect(),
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

    /// A plain icon of `side`: a translucent grey, so the badge's paint is visible against it.
    fn plain(side: u32) -> Vec<u8> {
        [60, 70, 80, 200].repeat((side * side) as usize)
    }

    #[test]
    fn the_icons_are_the_plain_icons_at_a_count_of_zero() {
        let icons: Vec<_> = [22, 24, 32].map(|s| (s, plain(s))).to_vec();
        let item = item_model(TrayModel::default(), &icons);
        let expected: Vec<_> = icons
            .iter()
            .map(|(s, rgba)| (*s, argb_bytes(rgba)))
            .collect();
        assert_eq!(item.icon_pixmaps, expected);
    }

    #[test]
    fn the_count_is_painted_into_every_icon_where_the_badge_is_opaque() {
        for count in [1, 7, 10, 250] {
            let icons: Vec<_> = [22, 24, 32].map(|s| (s, plain(s))).to_vec();
            let model = TrayModel {
                count,
                ..TrayModel::default()
            };
            let item = item_model(model, &icons);
            assert_eq!(item.icon_pixmaps.len(), 3);
            for ((side, rgba), (got_side, got)) in icons.iter().zip(&item.icon_pixmaps) {
                assert_eq!(got_side, side);
                let badge = badge_rgba(count, *side);
                let plain_argb = argb_bytes(rgba);
                let badge_argb = argb_bytes(&badge);
                let mut painted = 0;
                for ((g, p), b) in got
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(plain_argb.as_chunks::<4>().0)
                    .zip(badge_argb.as_chunks::<4>().0)
                {
                    // ARGB: byte 0 is the alpha. The badge is either opaque or absent.
                    if b[0] == 255 {
                        assert_eq!(g, b, "an opaque badge pixel replaces the icon's");
                        painted += 1;
                    } else {
                        assert_eq!(g, p, "elsewhere the icon is untouched");
                    }
                }
                assert!(painted > 20, "side {side}, count {count}: {painted}");
            }
        }
    }

    #[test]
    fn the_model_converts_to_the_items_pixel_order() {
        // 2 × 2 RGBA pixels, row by row.
        let rgba: Vec<u8> = (1..=16).collect();
        let model = TrayModel {
            tooltip: "tip".into(),
            attention: true,
            count: 0,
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
        let icons = [(1, vec![10, 20, 30, 40]), (2, rgba)];
        let item = item_model(model, &icons);
        // ARGB32 in network byte order: A R G B per pixel.
        let argb = vec![4, 1, 2, 3, 8, 5, 6, 7, 12, 9, 10, 11, 16, 13, 14, 15];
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
