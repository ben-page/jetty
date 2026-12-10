//! Menu-chosen settings: the font size (zoom, per window and never saved on its own), the tab
//! style and the tab position, applied at once; the tab settings and Save Font Size as Default
//! are queued for the config file (see `persist`).

use jetty_config::{SettingChange, TabPosition, TabStyle};

use super::ClientApp;
use super::persist::SettingsWriter;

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

/// Zooms to `px` (clamped) and marks the font dirty. Takes no writer: a zoom never saves.
fn zoom(font_px: &mut f32, font_dirty: &mut bool, px: f32) {
    if let Some(px) = zoom_target(*font_px, px) {
        *font_px = px;
        *font_dirty = true;
    }
}

/// Queues `font_px` as the saved default; nothing happens without a writer.
fn queue_font_save(writer: Option<&SettingsWriter>, font_px: f32) {
    if let Some(w) = writer {
        w.save(SettingChange::FontSize(font_px));
    }
}

impl ClientApp {
    /// Zooms this window only; nothing is saved (see [`Self::save_font_size`]).
    pub(super) fn set_font_px(&mut self, px: f32) {
        zoom(&mut self.font_px, &mut self.render_changes.font, px);
    }

    /// Font Reset: back to the size last loaded from the config file.
    pub(super) fn reset_font_px(&mut self) {
        self.set_font_px(self.settings.font.size_px);
    }

    /// "Save Font Size as Default": writes this window's size to `font.size_px`.
    ///
    /// `settings.font.size_px` (the size last loaded) is deliberately left alone: the
    /// file's next reload sets it. Were it set here and the write to fail, the next
    /// unrelated reload would see this window as not zoomed and resize it to the old
    /// file value. Until the reload, `hold_pending` keeps the older file value out; after
    /// it, the window's size equals the file's.
    pub(super) fn save_font_size(&self) {
        queue_font_save(self.settings_writer.as_ref(), self.font_px);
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

    /// Queues a menu choice for the config file.
    pub(super) fn save_setting(&self, change: SettingChange) {
        #[cfg(test)]
        self.recorded.saved.borrow_mut().push(change.clone());
        if let Some(w) = &self.settings_writer {
            w.save(change);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::persist::PendingSetting;
    use super::*;

    #[test]
    fn zoom_is_per_window() {
        // Not zoomed: follows the file.
        assert_eq!(next_font_px(14.0, 14.0, 16.0), 16.0);
        // Zoomed: keeps its own size.
        assert_eq!(next_font_px(18.0, 14.0, 16.0), 18.0);
        // Zoomed up and back to the loaded size: follows again.
        assert_eq!(next_font_px(14.5, 14.5, 20.0), 20.0);
    }

    #[test]
    fn font_steps_are_clamped_and_unchanged_sizes_are_ignored() {
        assert_eq!(zoom_target(14.0, 15.0), Some(15.0));
        assert_eq!(zoom_target(14.0, 14.0), None);
        assert_eq!(zoom_target(FONT_MAX, FONT_MAX + 1.0), None);
        assert_eq!(zoom_target(FONT_MIN + 1.0, 1.0), Some(FONT_MIN));
    }

    /// A writer on `path` whose reads nobody takes.
    fn writer(path: &std::path::Path) -> SettingsWriter {
        let (reads, _) = crossbeam_channel::unbounded();
        SettingsWriter::start(
            path.to_owned(),
            jetty_config::Settings::default(),
            reads,
            egui::Context::default(),
        )
        .expect("start")
    }

    fn wait_written(w: &SettingsWriter) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while w.is_pending(PendingSetting::FontSize) {
            assert!(std::time::Instant::now() < end, "the write never finished");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn font_bigger_saves_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let w = writer(&path);
        let (mut px, mut dirty) = (14.0, false);
        zoom(&mut px, &mut dirty, 15.0);
        zoom(&mut px, &mut dirty, 13.0);
        zoom(&mut px, &mut dirty, 14.0);
        assert!(dirty);
        assert!(!w.is_pending(PendingSetting::FontSize));
        drop(w); // flushes anything queued
        assert!(!path.exists(), "a zoom wrote the config file");
    }

    #[test]
    fn save_font_size_writes_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let w = writer(&path);
        queue_font_save(Some(&w), 18.0);
        assert!(w.is_pending(PendingSetting::FontSize));
        wait_written(&w);
        assert!(
            std::fs::read_to_string(&path)
                .expect("written")
                .contains("18")
        );
        // No writer: nothing to do, no panic.
        queue_font_save(None, 18.0);
    }
}
