//! The settings dialog's state, and the one way settings reach the window.
//!
//! A file reload, a preview of the dialog's draft and Cancel all apply
//! settings through [`ClientApp::apply_settings`], so the three cannot drift
//! apart. A Save's reply carries the file as written, which applies as a
//! reload does. The dialog is drawn by [`draw`].

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use jetty_config::{Category, Entry, Settings, entry};
use jetty_protocol::{ClientMsg, LaunchPlace};
use jetty_render::FontFamilies;

use super::persist::{self, PendingSetting, SaveReply};
use super::{
    ClientApp, Dialog, NewShortcuts, chrome, load_bindings, opacity_notice, view_settings,
};
use crate::settings_dialog::draft::Draft;
use crate::settings_dialog::open_config::open_config_launch;
use crate::settings_dialog::search::search;

mod draw;
mod prompt;
#[cfg(test)]
mod tests;

pub(super) use draw::{SettingsOutcome, show_settings};

/// The error shown when no writer thread will answer a Save.
const WRITER_STOPPED: &str = "Settings not saved: the settings writer stopped";

/// The notice for Open config.toml with no live connection to the server,
/// which would start the editor's tab.
pub(super) const NOT_CONNECTED_FOR_CONFIG: &str =
    "Not connected to the server: config.toml was not opened.";

/// The open settings dialog.
pub(super) struct SettingsDialog {
    /// The edits, over the settings last loaded from the file.
    pub(super) draft: Draft,
    /// The window's font size when the dialog opened (it may be zoomed), which
    /// Cancel restores.
    pub(super) opened_font_px: f32,
    /// The page shown while the search box is empty.
    pub(super) category: Category,
    /// The search box's text.
    pub(super) query: String,
    /// The installed font families, filled once after opening (see
    /// `apply_render_changes`); empty until then.
    pub(super) fonts: FontFamilies,
    /// The reply to a Save in progress.
    pub(super) saving: Option<Receiver<SaveReply>>,
    /// The last Save's error, shown in the dialog.
    pub(super) error: Option<String>,
    /// Asking whether to discard the edits.
    pub(super) confirm_discard: bool,
    /// The search result for `results_for`, recomputed only when the query
    /// changes.
    results: Vec<(Category, Vec<&'static Entry>)>,
    /// The query `results` is for.
    results_for: String,
}

impl SettingsDialog {
    /// A dialog with no edits, over `settings`, for a window showing
    /// `font_px`, on the Appearance page.
    pub(super) fn new(settings: Settings, font_px: f32) -> Self {
        Self {
            draft: Draft::new(settings),
            opened_font_px: font_px,
            category: Category::Appearance,
            query: String::new(),
            fonts: FontFamilies::default(),
            saving: None,
            error: None,
            confirm_discard: false,
            results: search(""),
            results_for: String::new(),
        }
    }

    /// The entries matching the search box, by category; recomputed only
    /// when the query changed since the last call.
    fn results(&mut self) -> &[(Category, Vec<&'static Entry>)] {
        if self.results_for != self.query {
            self.results = search(&self.query);
            self.results_for.clone_from(&self.query);
        }
        &self.results
    }
}

impl ClientApp {
    /// File › Settings…: opens the settings dialog over the settings the
    /// window shows, unless a dialog is open already. The font list is
    /// read once, by the next `apply_render_changes`.
    pub(super) fn open_settings(&mut self) {
        if self.dialog.is_open() {
            return;
        }
        let d = Dialog::Settings(Box::new(SettingsDialog::new(
            self.settings.clone(),
            self.font_px,
        )));
        if self.open_dialog(d) {
            self.render_changes.font_list = true;
        }
    }

    /// Shows the open settings dialog for one frame and carries out what the
    /// user did: an edit previews; Save writes the draft; Cancel puts the
    /// window back and closes, asking first when there are edits.
    pub(super) fn show_settings_dialog(&mut self) {
        if self.poll_save() {
            return;
        }
        let Some(Dialog::Settings(d)) = self.dialog.as_mut() else {
            return;
        };
        let pending = d.saving.is_some();
        let outcome = show_settings(
            &self.ctx,
            d,
            &self.settings.profiles,
            &self.chrome,
            self.config_error.as_deref(),
        );
        if pending {
            // The writer wakes the context when it replies; this is the
            // backstop.
            self.ctx.request_repaint_after(Duration::from_millis(100));
        }
        match outcome {
            SettingsOutcome::Changed => self.preview_settings(),
            SettingsOutcome::Save => self.save_settings(),
            // A Save still pending may land after this: its reply goes with
            // the dialog, so only the watcher's reload brings the file in.
            SettingsOutcome::Cancel if d.draft.is_dirty() => d.confirm_discard = true,
            // Closing unsaved puts the window back (`close_dialog`'s duty).
            SettingsOutcome::Cancel | SettingsOutcome::Discard => self.close_dialog(),
            // A new tab runs the editor; the dialog stays open.
            SettingsOutcome::OpenConfig if !self.is_live() => {
                self.show_notice(NOT_CONNECTED_FOR_CONFIG);
            }
            SettingsOutcome::OpenConfig => {
                let spec = open_config_launch(&self.settings_path);
                self.send(ClientMsg::Launch {
                    spec,
                    place: LaunchPlace::NewTab,
                });
            }
            SettingsOutcome::Open => {}
        }
    }

    /// Save: hands the draft to the writer thread. An empty draft closes
    /// without writing.
    fn save_settings(&mut self) {
        let Some(Dialog::Settings(d)) = self.dialog.as_mut() else {
            return;
        };
        let edits = d.draft.edits();
        if edits.is_empty() {
            // Nothing previewed: nothing to put back.
            self.close_answered_dialog();
            return;
        }
        d.error = None;
        match &self.settings_writer {
            Some(w) => d.saving = Some(w.save_batch(edits)),
            None => d.error = Some(WRITER_STOPPED.to_owned()),
        }
    }

    /// Reads the pending Save's reply, if it came. `Ok` closes the dialog
    /// and applies the file as read back after the write, as a reload does
    /// (settings that do not preview take effect here, with no watcher); an
    /// error stays in the dialog with the draft. Returns whether the dialog
    /// closed.
    fn poll_save(&mut self) -> bool {
        let Some(Dialog::Settings(d)) = self.dialog.as_mut() else {
            return false;
        };
        let Some(rx) = &d.saving else {
            return false;
        };
        match rx.try_recv() {
            Ok(Ok(file)) => {
                // Saved: nothing to put back. The file goes the reload way,
                // over the preview, with the dialog closed.
                self.close_answered_dialog();
                self.apply_reload(file);
                // What it changed is carried out next frame (`logic`'s
                // prefs, the renderer's changes): ask for it now.
                self.ctx.request_repaint();
                return true;
            }
            Ok(Err(e)) => d.error = Some(e.to_string()),
            Err(TryRecvError::Disconnected) => d.error = Some(WRITER_STOPPED.to_owned()),
            Err(TryRecvError::Empty) => return false,
        }
        d.saving = None;
        false
    }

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
        let old = match self.dialog.as_ref() {
            Some(Dialog::Settings(d)) => d.draft.base(),
            _ => &self.settings,
        };
        let held = persist::hold_pending(new, old, is_pending);
        // A held tab setting keeps the window's own value, which a menu
        // choice set before the file had it.
        let (style, place) = (self.tab_style, self.tab_position);
        if let Some(Dialog::Settings(d)) = self.dialog.as_mut() {
            // The size the window had at opening follows the file like any
            // window's would (D14): a zoomed one keeps its zoom.
            d.opened_font_px = view_settings::next_font_px(
                d.opened_font_px,
                d.draft.base().font.size_px,
                held.font.size_px,
            );
            d.draft.rebase(held);
            // A failed Save's error is as stale as the banner.
            d.error = None;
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
        self.config_error = None;
        tracing::info!("settings reloaded");
    }

    /// Applies the open dialog's draft, as far as its entries preview. The
    /// window shows the draft's font size, or with none the size it had when
    /// the dialog opened (so a zoom survives a reverted edit). Does nothing
    /// with no dialog open.
    pub(super) fn preview_settings(&mut self) {
        let Some(Dialog::Settings(d)) = self.dialog.as_ref() else {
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
    pub(super) fn restore_settings(&mut self) {
        let Some(Dialog::Settings(d)) = self.dialog.as_ref() else {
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
