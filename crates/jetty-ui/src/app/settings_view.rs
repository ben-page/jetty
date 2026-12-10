//! The settings dialog's state, and the one way settings reach the window.
//!
//! A file reload, a preview of the dialog's draft and Cancel all apply
//! settings through [`ClientApp::apply_settings`], so the three cannot drift
//! apart. A Save's answer carries the file as read after the write, which
//! applies as a reload does, whether or not the dialog that saved is still
//! open; reloads and answers come on one channel in the order the file was
//! read ([`ClientApp::apply_file_reads`]). The dialog is drawn by [`draw`].

use std::time::Duration;

use crossbeam_channel::TryRecvError;
use jetty_config::{Category, Entry, Loaded, Settings, entry};
use jetty_protocol::{ClientMsg, LaunchPlace};
use jetty_render::FontFamilies;

use super::persist::{self, FileRead, PendingSetting, SaveOutcome};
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

/// How often a pending Save's answer is looked for when nothing else asks
/// for a frame (the writer wakes the window when it answers). A writer that
/// hangs keeps this 10 Hz repaint going, and every later Save disabled,
/// until it answers: the writer is serial, so no later Save could be
/// written first anyway.
const SAVE_BACKSTOP: Duration = Duration::from_millis(100);

/// The notice for Open config.toml with no live connection to the server,
/// which would start the editor's tab.
pub(super) const NOT_CONNECTED_FOR_CONFIG: &str =
    "Not connected to the server: config.toml was not opened.";

/// A Save the writer has not answered yet, held by the window so that it
/// applies whatever becomes of the dialog that saved. The answer comes on
/// the window's one channel of file reads ([`FileRead::Saved`]).
pub(super) struct PendingSave {
    /// The saving dialog's base, the settings from before the Save, which
    /// a failure puts back once that dialog is gone if there is no file read
    /// after it to apply instead (the writer stopped).
    base: Settings,
    /// The window's font size when the saving dialog opened (it may have
    /// been zoomed), put back after a failure with that dialog gone.
    opened_font_px: f32,
    /// The window's font size when Save was pressed: a failure puts
    /// `opened_font_px` back only if the window still shows this, so a zoom
    /// since then is kept.
    saved_font_px: f32,
}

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
    /// Whether this dialog's Save is the one pending: its reply closes the
    /// dialog, and its failure stays in it.
    pub(super) saving: bool,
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
            saving: false,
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
        if self.apply_file_reads() {
            return;
        }
        // Any Save of this window, not only this dialog's: one is answered
        // at a time.
        let save_pending = self.pending_save.is_some();
        let Some(Dialog::Settings(d)) = self.dialog.as_mut() else {
            return;
        };
        let outcome = show_settings(
            &self.ctx,
            d,
            save_pending,
            &self.settings.profiles,
            &self.chrome,
            &self.config_errors,
        );
        match outcome {
            SettingsOutcome::Changed => self.preview_settings(),
            SettingsOutcome::Save => self.save_settings(),
            // While its own Save is pending the edits are being saved, not
            // lost: nothing to ask.
            SettingsOutcome::Cancel if d.draft.is_dirty() && !d.saving => {
                d.confirm_discard = true;
            }
            // Closing unsaved puts the window back (`close_dialog`'s duty),
            // unless its Save is pending: the answer applies what was sent
            // (`apply_file_reads`).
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
    /// without writing. Does nothing while a Save is pending (its button is
    /// disabled then): the window waits for one answer at a time.
    fn save_settings(&mut self) {
        if self.pending_save.is_some() {
            return;
        }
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
        if self
            .settings_writer
            .as_ref()
            .is_some_and(|w| w.save_batch(edits))
        {
            self.pending_save = Some(PendingSave {
                base: d.draft.base().clone(),
                opened_font_px: d.opened_font_px,
                saved_font_px: self.font_px,
            });
            d.saving = true;
        } else {
            if self.settings_writer.is_some() {
                // Nobody else logs a writer that went away.
                tracing::warn!("settings not saved: the settings writer stopped");
            }
            d.error = Some(WRITER_STOPPED.to_owned());
        }
    }

    /// Applies the reads of the config file that came since the last call,
    /// in the order they were made, so the last applied is the newest file:
    /// a reload as [`Self::apply_reload`], a Save's answer as
    /// [`Self::on_saved`]. With the channel gone (the writer thread ended)
    /// a pending Save fails, as nothing will answer it, and the writer is
    /// let go ([`Self::writer_gone`]). Called by `logic`
    /// every frame, so reads apply with no dialog open or the window hidden,
    /// and by the dialog before it draws. While a Save is pending, asks for
    /// a frame after [`SAVE_BACKSTOP`]. Returns whether the dialog that
    /// saved closed.
    pub(super) fn apply_file_reads(&mut self) -> bool {
        let mut closed = false;
        loop {
            match self.settings_rx.try_recv() {
                Ok(FileRead::Reload(loaded)) => self.apply_reload(loaded),
                Ok(FileRead::Saved(outcome)) => closed |= self.on_saved(outcome),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.writer_gone();
                    break;
                }
            }
        }
        if self.pending_save.is_some() {
            // The writer wakes the context when it answers; this is the
            // backstop.
            self.ctx.request_repaint_after(SAVE_BACKSTOP);
        }
        closed
    }

    /// The pending Save's answer, whatever became of the dialog that saved.
    /// A good write applies the file as read back after it, as a reload does
    /// (settings that do not preview take effect here): it closes the dialog
    /// that saved if that is still open; a newer settings dialog stays open,
    /// its edits over the saved file (the reload path's rebase), so closing
    /// that one unsaved cannot put back the settings from before the Save. A
    /// failed write is [`Self::save_failed`]'s. Returns whether the dialog
    /// closed.
    fn on_saved(&mut self, outcome: SaveOutcome) -> bool {
        let Some(pending) = self.pending_save.take() else {
            // No Save is sent without one held; should one come anyway, it
            // is a read of the file like any other.
            let (SaveOutcome::Written(file) | SaveOutcome::Failed { file, .. }) = outcome;
            self.apply_reload(file);
            return false;
        };
        match outcome {
            SaveOutcome::Written(file) => {
                let saver_open =
                    matches!(self.dialog.as_ref(), Some(Dialog::Settings(d)) if d.saving);
                // Saved: nothing to put back. The file goes the reload way,
                // over the preview, with the dialog that saved closed.
                if saver_open {
                    self.close_answered_dialog();
                }
                self.apply_reload(file);
                // What it changed is carried out next frame (`logic`'s
                // prefs, the renderer's changes): ask for it now.
                self.ctx.request_repaint();
                saver_open
            }
            SaveOutcome::Failed { error, file } => {
                // The writer thread has logged it.
                let error = error.to_string();
                let notice = format!("Settings not saved: {error}");
                self.save_failed(pending, error, notice, Some(file));
                false
            }
        }
    }

    /// The writer's channel is gone: its thread ended (the writer is its
    /// only sender). A pending Save fails with nothing read after it, and
    /// the window lets go of the writer, logging it once: the file is no
    /// longer saved or reloaded live, and a later Save is refused at once.
    /// With no writer (the watcher reads directly, or nothing does) there is
    /// nothing to let go.
    fn writer_gone(&mut self) {
        if let Some(pending) = self.pending_save.take() {
            // Nobody else logs a writer that went away.
            tracing::warn!("settings not saved: the settings writer stopped");
            self.save_failed(
                pending,
                WRITER_STOPPED.to_owned(),
                WRITER_STOPPED.to_owned(),
                None,
            );
        }
        if self.settings_writer.take().is_some() {
            tracing::warn!(
                "the settings writer stopped: settings will not be saved or reload live"
            );
        }
    }

    /// A Save that wrote nothing. `error` stays in the dialog that saved,
    /// which keeps its draft, and nothing applies. With that dialog gone
    /// (closed while saving, so its preview stayed) the window shows
    /// `notice` and applies `file`, the file as read after the failure, as a
    /// reload (so a reload or a zoom applied meanwhile is not undone, and a
    /// newer settings dialog rebases onto it). With no such read (the
    /// writer stopped) it puts back the settings from before the Save the
    /// reload way instead, keeping the file's error banner: a failed write
    /// does not make the file good. Either way the window goes back to the
    /// font size it had when the saving dialog opened, unless it was zoomed
    /// since Save was pressed.
    fn save_failed(
        &mut self,
        pending: PendingSave,
        error: String,
        notice: String,
        file: Option<Loaded>,
    ) {
        if let Some(Dialog::Settings(d)) = self.dialog.as_mut()
            && d.saving
        {
            d.saving = false;
            d.error = Some(error);
            return;
        }
        let zoomed_since = pending.saved_font_px.to_bits() != self.font_px.to_bits();
        let opened = if let Some(file) = file {
            // The size at opening follows the file like any window's would:
            // a zoomed one keeps its zoom.
            let opened = view_settings::next_font_px(
                pending.opened_font_px,
                pending.base.font.size_px,
                file.settings.font.size_px,
            );
            self.apply_reload(file);
            opened
        } else {
            let banner = std::mem::take(&mut self.config_errors);
            self.on_settings_loaded(pending.base);
            self.config_errors = banner;
            pending.opened_font_px
        };
        // After the reload, whose own notice (errors, opacity) it replaces.
        self.show_notice(notice);
        if !zoomed_since
            && !matches!(self.dialog.as_ref(), Some(Dialog::Settings(_)))
            && opened.to_bits() != self.font_px.to_bits()
        {
            self.font_px = opened;
            self.render_changes.font = true;
        }
    }

    /// Applies `new` to the window: colours, font (a zoomed window keeps its
    /// size), ligatures, emoji, cursor, opacity, the unfocused panes' dim, shortcuts, profiles, tab
    /// style and position, the activity panel and the chrome. Touches no
    /// channel and no writer.
    pub(super) fn apply_settings(&mut self, new: Settings) {
        if new.colors != self.settings.colors {
            self.render_changes.colors = true;
        }
        // Family, size or fallbacks: `set_font` applies all three.
        // A zoomed window keeps its size; family or fallbacks apply.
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
        if new.panes != self.settings.panes {
            self.render_changes.dim = true;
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
        #[cfg(test)]
        {
            self.recorded.reloads += 1;
        }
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
            // window's would: a zoomed one keeps its zoom.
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
        self.config_errors.clear();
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
