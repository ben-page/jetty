//! The service's ports on Jetty's own D-Bus client: [`Notifications`] as the [`Notifier`], and a
//! [`StatusNotifier`] with the helper's icon artwork as the [`TrayIcon`].

use jetty_dbus::{Notification, Notifications, StatusNotifier, TrayModel};

use crate::TrayError;
use crate::ports::{Notifier, TrayIcon};

impl Notifier for Notifications {
    fn capabilities(&self) -> Result<Vec<String>, TrayError> {
        Ok(Notifications::capabilities(self)?)
    }

    fn notify(&self, n: &Notification) -> Result<u32, TrayError> {
        Ok(Notifications::notify(self, n)?)
    }

    fn close(&self, id: u32) -> Result<(), TrayError> {
        Ok(Notifications::close(self, id)?)
    }
}

/// The tray item with the icon as pixmaps, for hosts that cannot find `jetty-symbolic` in the icon theme.
#[derive(Debug)]
pub struct SniTray {
    item: StatusNotifier,
    icons: Vec<(u32, Vec<u8>)>,
}

impl SniTray {
    /// Wraps a started `item`; every model it is given carries `icons` (side in pixels, ARGB32 pixels in network
    /// byte order), which should be what the item was started with.
    pub fn new(item: StatusNotifier, icons: Vec<(u32, Vec<u8>)>) -> Self {
        Self { item, icons }
    }
}

impl TrayIcon for SniTray {
    fn set(&self, mut m: TrayModel) -> Result<(), TrayError> {
        m.icon_pixmaps.clone_from(&self.icons);
        Ok(self.item.set(m)?)
    }

    fn hide(&self) -> Result<(), TrayError> {
        Ok(self.item.hide()?)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_badge_cap_is_the_tray_items_pixmap_cap() {
        assert_eq!(crate::badge::MAX_BADGE_SIDE, jetty_dbus::MAX_PIXMAP_SIZE);
    }
}
