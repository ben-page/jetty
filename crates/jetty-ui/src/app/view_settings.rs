//! View-menu settings: the font size (zoom) and the tab style, applied at
//! once and queued for the config file (see `persist`).

use jetty_config::{SettingChange, TabStyle};

use super::ClientApp;

/// Font size limits (as validated in the settings).
const FONT_MIN: f32 = 4.0;
const FONT_MAX: f32 = 200.0;

impl ClientApp {
    pub(super) fn set_font_px(&mut self, px: f32) {
        let px = px.clamp(FONT_MIN, FONT_MAX);
        if (px - self.font_px).abs() > f32::EPSILON {
            self.font_px = px;
            self.render_changes.font = true;
            self.save_setting(SettingChange::FontSize(px));
        }
    }

    pub(super) fn set_tab_style(&mut self, style: TabStyle) {
        if style != self.tab_style {
            self.tab_style = style;
            self.save_setting(SettingChange::TabStyle(style));
        }
    }

    /// Queues a View-menu choice for the config file.
    fn save_setting(&self, change: SettingChange) {
        if let Some(w) = &self.settings_writer {
            w.save(change);
        }
    }
}
