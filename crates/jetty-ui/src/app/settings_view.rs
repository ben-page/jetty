//! The settings dialog's state, and the one way settings reach the window.
//!
//! A file reload, a preview of the dialog's draft and Cancel all apply
//! settings through [`ClientApp::apply_settings`], so the three cannot drift
//! apart. Drawing the dialog comes later; this is its state and wiring.

use jetty_config::{Settings, entry};

use super::persist::{self, PendingSetting};
use super::{
    ClientApp, Dialog, NewShortcuts, chrome, load_bindings, opacity_notice, view_settings,
};
use crate::settings_dialog::draft::Draft;

/// The open settings dialog.
// Opened by the next change; until then only the tests open it.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct SettingsDialog {
    /// The edits, over the settings last loaded from the file.
    pub(super) draft: Draft,
    /// The window's font size when the dialog opened (it may be zoomed), which
    /// Cancel restores.
    pub(super) opened_font_px: f32,
}

#[cfg_attr(not(test), allow(dead_code))]
impl SettingsDialog {
    /// A dialog with no edits, over `settings`, for a window showing `font_px`.
    pub(super) fn new(settings: Settings, font_px: f32) -> Self {
        Self {
            draft: Draft::new(settings),
            opened_font_px: font_px,
        }
    }
}

impl ClientApp {
    /// Applies `new` to the window: colours, font (a zoomed window keeps its
    /// size, D14), ligatures, emoji, cursor, opacity, shortcuts, profiles, tab
    /// style and position, the activity panel and the chrome. Touches no
    /// channel and no writer.
    pub(super) fn apply_settings(&mut self, new: Settings) {
        if new.colors != self.settings.colors {
            self.render_changes.colors = true;
        }
        // Family, size or fallbacks: `set_font` applies all three.
        // A zoomed window keeps its size (D14); family or fallbacks apply.
        let next =
            view_settings::next_font_px(self.font_px, self.settings.font.size_px, new.font.size_px);
        let mut same_size = new.font.clone();
        same_size.size_px = self.settings.font.size_px;
        // Ligatures alone need no new font: `set_ligatures` applies them.
        same_size.ligatures = self.settings.font.ligatures;
        if same_size != self.settings.font || next.to_bits() != self.font_px.to_bits() {
            self.font_px = next;
            self.render_changes.font = true;
        }
        if new.font.ligatures != self.settings.font.ligatures {
            self.render_changes.ligatures = true;
        }
        if new.emoji_font != self.settings.emoji_font {
            self.render_changes.emoji = true;
        }
        if new.cursor != self.settings.cursor {
            self.render_changes.cursor = true;
        }
        if new.window.opacity.to_bits() != self.settings.window.opacity.to_bits() {
            self.render_changes.opacity = true;
            if let Some(text) = opacity_notice(self.transparent, new.window.opacity) {
                self.show_notice(text);
            }
        }
        self.bindings = load_bindings(&new);
        self.new_shortcuts = NewShortcuts::new(&self.bindings);
        if let Some(ov) = &mut self.overview {
            ov.set_bindings(&self.bindings);
        }
        self.profiles.reload(&new);
        self.tab_style = new.tabs.style;
        self.tab_position = new.tabs.position;
        if new.activity_panel != self.settings.activity_panel {
            self.geom.valid = false;
        }
        let colors = self.render_changes.colors;
        self.settings = new;
        if colors {
            self.chrome = chrome::chrome_colors(&self.settings.colors);
            chrome::apply_style(&self.ctx, &self.chrome);
            self.refresh_tab_decos();
        }
    }

    /// One good reload of the config file. A value with a save pending keeps
    /// what the window shows. With the settings dialog open, the held result
    /// becomes the draft's new base and the draft's preview is applied;
    /// otherwise the held result is applied.
    pub(super) fn on_settings_loaded(&mut self, new: Settings) {
        let dragging = self.panel_drag.is_some();
        let is_pending = |s| {
            let queued = self
                .settings_writer
                .as_ref()
                .is_some_and(|w| w.is_pending(s));
            persist::held_during_drag(s, queued, dragging)
        };
        let tabs = is_pending(PendingSetting::TabStyle);
        let position = is_pending(PendingSetting::TabPosition);
        // What the file held last, not a preview of it.
        let old = match &self.dialog {
            Some(Dialog::Settings(d)) => d.draft.base(),
            _ => &self.settings,
        };
        let held = persist::hold_pending(new, old, is_pending);
        // A held tab setting keeps the window's own value, which a menu
        // choice set before the file had it.
        let (style, place) = (self.tab_style, self.tab_position);
        if let Some(Dialog::Settings(d)) = &mut self.dialog {
            // The size the window had at opening follows the file like any
            // window's would (D14): a zoomed one keeps its zoom.
            d.opened_font_px = view_settings::next_font_px(
                d.opened_font_px,
                d.draft.base().font.size_px,
                held.font.size_px,
            );
            d.draft.rebase(held);
            self.preview_settings();
        } else {
            self.apply_settings(held);
        }
        if tabs {
            self.tab_style = style;
        }
        if position {
            self.tab_position = place;
        }
        tracing::info!("settings reloaded");
    }

    /// Applies the open dialog's draft, as far as its entries preview. The
    /// window shows the draft's font size, or with none the size it had when
    /// the dialog opened (so a zoom survives a reverted edit). Does nothing
    /// with no dialog open.
    pub(super) fn preview_settings(&mut self) {
        let Some(Dialog::Settings(d)) = &self.dialog else {
            return;
        };
        let new = d.draft.preview();
        let px = if entry("font.size_px").is_some_and(|e| d.draft.is_changed(e)) {
            new.font.size_px
        } else {
            d.opened_font_px
        };
        self.apply_settings(new);
        if px.to_bits() != self.font_px.to_bits() {
            self.font_px = px;
            self.render_changes.font = true;
        }
    }

    /// Puts the window back as it was when the dialog opened: the draft's
    /// base, and the font size the window had then.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn restore_settings(&mut self) {
        let Some(Dialog::Settings(d)) = &self.dialog else {
            return;
        };
        let (base, opened) = (d.draft.base().clone(), d.opened_font_px);
        self.apply_settings(base);
        if opened.to_bits() != self.font_px.to_bits() {
            self.font_px = opened;
            self.render_changes.font = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use jetty_config::{SettingValue, TabStyle, entry};
    use jetty_protocol::ClientMsg;

    use super::*;
    use crate::workspaces::prefs_of;

    fn open(app: &mut ClientApp) {
        app.dialog = Some(Dialog::Settings(SettingsDialog::new(
            app.settings.clone(),
            app.font_px,
        )));
    }

    fn set(app: &mut ClientApp, key: &str, v: SettingValue) {
        let Some(Dialog::Settings(d)) = &mut app.dialog else {
            panic!("no settings dialog");
        };
        d.draft.set(entry(key).expect("entry"), v);
    }

    #[test]
    fn on_settings_loaded_applies_like_a_reload() {
        let mut app = ClientApp::for_test();
        let mut new = app.settings.clone();
        new.colors = jetty_config::scheme("solarized-light").expect("scheme");
        new.font.size_px += 2.0;
        new.tabs.style = TabStyle::Scroll;
        new.window.opacity = 0.8;
        app.on_settings_loaded(new.clone());
        assert_eq!(app.settings, new);
        assert!(app.render_changes.colors);
        assert!(app.render_changes.font);
        assert!(app.render_changes.opacity);
        assert_eq!(app.font_px.to_bits(), new.font.size_px.to_bits());
        assert_eq!(app.tab_style, TabStyle::Scroll);
        assert!(app.notice.is_some(), "opacity needs a new window");
    }

    #[test]
    fn a_reload_keeps_a_zoomed_windows_size() {
        let mut app = ClientApp::for_test();
        app.set_font_px(20.0);
        let mut new = app.settings.clone();
        new.font.size_px = 16.0;
        app.on_settings_loaded(new);
        assert_eq!(app.font_px.to_bits(), 20.0f32.to_bits());
        assert_eq!(app.settings.font.size_px.to_bits(), 16.0f32.to_bits());
    }

    #[test]
    fn preview_changes_colours_and_cancel_restores() {
        let mut app = ClientApp::for_test();
        assert_eq!(app.settings.colors.name(), "crisp-dark");
        open(&mut app);
        set(
            &mut app,
            "colors.scheme",
            SettingValue::Str("solarized-light".into()),
        );
        app.preview_settings();
        assert_eq!(app.settings.colors.name(), "solarized-light");
        assert!(app.render_changes.colors);
        app.render_changes = crate::app::RenderChanges::default();
        app.restore_settings();
        assert_eq!(app.settings.colors.name(), "crisp-dark");
        assert!(app.render_changes.colors);
    }

    #[test]
    fn preview_sends_no_prefs() {
        let mut app = ClientApp::for_test();
        let before = prefs_of(&app.settings);
        open(&mut app);
        // A value other than the file's, for a setting that reaches the prefs.
        let other = if app.settings.workspaces.window_mode == jetty_config::WindowMode::Switcher {
            "window"
        } else {
            "switcher"
        };
        set(
            &mut app,
            "workspaces.window_mode",
            SettingValue::Str(other.into()),
        );
        app.preview_settings();
        assert_eq!(prefs_of(&app.settings), before, "prefs apply at Save");
        assert!(
            !app.take_sent()
                .iter()
                .any(|m| matches!(m, ClientMsg::SetPrefs(_)))
        );
    }

    #[test]
    fn cancel_restores_a_zoomed_window() {
        let mut app = ClientApp::for_test();
        let mut file = app.settings.clone();
        file.font.size_px = 14.0;
        app.apply_settings(file);
        app.set_font_px(20.0);
        open(&mut app);
        set(&mut app, "font.size_px", SettingValue::Float(16.0));
        app.preview_settings();
        assert_eq!(app.font_px.to_bits(), 16.0f32.to_bits());
        app.restore_settings();
        assert_eq!(app.font_px.to_bits(), 20.0f32.to_bits());
        assert_eq!(app.settings.font.size_px.to_bits(), 14.0f32.to_bits());
    }

    #[test]
    fn a_rebase_then_cancel_follows_the_file_in_an_unzoomed_window() {
        let mut app = ClientApp::for_test();
        let mut file = app.settings.clone();
        file.font.size_px = 14.0;
        app.apply_settings(file.clone());
        assert_eq!(app.font_px.to_bits(), 14.0f32.to_bits());
        open(&mut app);
        file.font.size_px = 16.0;
        app.on_settings_loaded(file.clone());
        assert_eq!(app.font_px.to_bits(), 16.0f32.to_bits());
        app.restore_settings();
        assert_eq!(app.font_px.to_bits(), 16.0f32.to_bits());
        // Still following the file: not read as a zoom.
        app.dialog = None;
        file.font.size_px = 17.0;
        app.on_settings_loaded(file);
        assert_eq!(app.font_px.to_bits(), 17.0f32.to_bits());
    }

    #[test]
    fn a_reverted_font_edit_shows_the_zoomed_size_again() {
        let mut app = ClientApp::for_test();
        let mut file = app.settings.clone();
        file.font.size_px = 14.0;
        app.apply_settings(file);
        app.set_font_px(20.0);
        open(&mut app);
        set(&mut app, "font.size_px", SettingValue::Float(16.0));
        app.preview_settings();
        assert_eq!(app.font_px.to_bits(), 16.0f32.to_bits());
        set(&mut app, "font.size_px", SettingValue::Float(14.0));
        app.preview_settings();
        assert_eq!(app.font_px.to_bits(), 20.0f32.to_bits());
        assert!(app.render_changes.font);
    }

    #[test]
    fn a_reload_while_open_keeps_previewing_the_draft() {
        let mut app = ClientApp::for_test();
        open(&mut app);
        set(
            &mut app,
            "colors.scheme",
            SettingValue::Str("gruvbox-dark".into()),
        );
        app.preview_settings();
        let mut new = app.settings.clone();
        new.colors = jetty_config::scheme("crisp-dark").expect("scheme");
        new.tabs.style = TabStyle::Scroll;
        app.on_settings_loaded(new);
        assert_eq!(app.settings.colors.name(), "gruvbox-dark");
        assert_eq!(app.tab_style, TabStyle::Scroll);
    }
}
