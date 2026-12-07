//! View-menu settings: the font size (zoom), the tab style and the tab position, applied at
//! once and queued for the config file (see `persist`).

use jetty_config::{SettingChange, TabPosition, TabStyle};

use super::ClientApp;

/// Font size limits (as validated in the settings).
const FONT_MIN: f32 = 4.0;
const FONT_MAX: f32 = 200.0;

/// The font size to show after the config file's `size_px` went from
/// `loaded_before` to `loaded_now`: a window that is not zoomed follows the file,
/// a zoomed one keeps its own size (D14).
///
/// "Not zoomed" is `current == loaded_before` within `f32::EPSILON`. That is safe
/// because the sizes are exact: a window that follows the file copies the value
/// (`font_px = loaded`), and zoom moves in whole steps from it. A step sequence that
/// returns to the loaded value only inexactly (a fractional size) reads as zoomed,
/// which keeps the window's size: the harmless direction.
pub(super) fn next_font_px(current: f32, loaded_before: f32, loaded_now: f32) -> f32 {
    if (current - loaded_before).abs() <= f32::EPSILON {
        loaded_now
    } else {
        current
    }
}

/// `px` limited to the valid font sizes, or `None` when it is already `current`.
fn zoom_target(current: f32, px: f32) -> Option<f32> {
    let px = px.clamp(FONT_MIN, FONT_MAX);
    ((px - current).abs() > f32::EPSILON).then_some(px)
}

impl ClientApp {
    /// Zooms this window only; nothing is saved (see [`Self::save_font_size`]).
    pub(super) fn set_font_px(&mut self, px: f32) {
        if let Some(px) = zoom_target(self.font_px, px) {
            self.font_px = px;
            self.render_changes.font = true;
        }
    }

    /// Font Reset: back to the size last loaded from the config file.
    pub(super) fn reset_font_px(&mut self) {
        self.set_font_px(self.settings.font.size_px);
    }

    /// "Save Font Size as Default": writes this window's size to `font.size_px`.
    ///
    /// This window now counts the saved size as loaded, so Font Reset returns to it and
    /// the reload that follows our own write changes nothing here; `hold_pending` keeps
    /// an older file value out until the write lands. Other windows that are not zoomed
    /// follow the file.
    pub(super) fn save_font_size(&mut self) {
        self.settings.font.size_px = self.font_px;
        self.save_setting(SettingChange::FontSize(self.font_px));
    }

    pub(super) fn set_tab_style(&mut self, style: TabStyle) {
        if style != self.tab_style {
            self.tab_style = style;
            self.save_setting(SettingChange::TabStyle(style));
        }
    }

    pub(super) fn set_tab_position(&mut self, position: TabPosition) {
        if position != self.tab_position {
            self.tab_position = position;
            self.save_setting(SettingChange::TabPosition(position));
        }
    }

    /// Queues a View-menu choice for the config file.
    fn save_setting(&self, change: SettingChange) {
        if let Some(w) = &self.settings_writer {
            w.save(change);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_is_per_window() {
        // Not zoomed: follows the file.
        assert_eq!(next_font_px(14.0, 14.0, 16.0), 16.0);
        // Zoomed: keeps its own size.
        assert_eq!(next_font_px(18.0, 14.0, 16.0), 18.0);
        // Zoomed back to the loaded size by whole steps: follows again.
        assert_eq!(next_font_px(14.5 + 1.0 - 1.0, 14.5, 20.0), 20.0);
    }

    #[test]
    fn font_steps_are_clamped_and_unchanged_sizes_are_ignored() {
        assert_eq!(zoom_target(14.0, 15.0), Some(15.0));
        assert_eq!(zoom_target(14.0, 14.0), None);
        assert_eq!(zoom_target(FONT_MAX, FONT_MAX + 1.0), None);
        assert_eq!(zoom_target(FONT_MIN + 1.0, 1.0), Some(FONT_MIN));
    }
}
