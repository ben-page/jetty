//! The Help menu: the shortcut list and About dialogs, and opening the user
//! guides through the injected `OpenUrl`.

use std::io;

use egui::{Context, Grid, Key, Ui};

use super::dialog_frame::{NARROW, WIDE, dialog};
use super::{ClientApp, Dialog};
use crate::help::{REPOSITORY_URL, USER_GUIDES_URL, about_lines, shortcut_rows};

impl ClientApp {
    /// Help › Keyboard Shortcuts: lists the shortcuts as they are bound now.
    pub(super) fn show_shortcuts(&mut self) {
        let rows = shortcut_rows(
            &self.bindings,
            &self.settings.profiles,
            &self.profiles.bindings,
            self.settings.menus.alt_tap,
        );
        self.dialog = Some(Dialog::Shortcuts(rows));
    }

    /// Help › User Guides: opens them in the browser; a failure shows where
    /// they are instead.
    pub(super) fn open_user_guides(&mut self) {
        if let Err(e) = (self.open_url)(USER_GUIDES_URL) {
            self.show_notice(guides_failure_notice(&e));
        }
    }
}

/// The notice for a failed Help › User Guides.
fn guides_failure_notice(e: &io::Error) -> String {
    format!("Could not open the user guides: {e}. They are at {USER_GUIDES_URL}.")
}

/// The shortcut list: a two-column grid (the frame scrolls it) and a Close
/// button (Escape closes too). Returns whether to close.
pub(super) fn show_shortcuts(ctx: &Context, rows: &[(String, String)]) -> bool {
    let body = |ui: &mut Ui| {
        ui.heading("Keyboard Shortcuts");
        ui.add_space(6.0);
        Grid::new("jetty-shortcuts")
            .num_columns(2)
            .striped(true)
            .spacing([24.0, 4.0])
            .show(ui, |ui| {
                for (what, keys) in rows {
                    ui.label(what.as_str());
                    // The last column wraps at the dialog's width.
                    let keys = egui::RichText::new(keys.as_str()).monospace();
                    ui.add(egui::Label::new(keys).wrap());
                    ui.end_row();
                }
            });
    };
    dialog(ctx, WIDE, body, close_row)
}

/// The About dialog: version, protocol, license and the repository.
pub(super) fn show_about(ctx: &Context) -> bool {
    let body = |ui: &mut Ui| {
        let [version, protocol, license] = about_lines();
        ui.heading(version);
        ui.label(protocol);
        ui.label(license);
        // A plain label: the UI opens no links itself (the browser is a port).
        ui.label(REPOSITORY_URL);
    };
    dialog(ctx, NARROW, body, close_row)
}

/// A Close button; Escape is Close too.
fn close_row(ui: &mut Ui) -> bool {
    ui.button("Close").clicked() || ui.input(|i| i.key_pressed(Key::Escape))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_open_names_the_error_and_the_address() {
        let e = io::Error::new(io::ErrorKind::NotFound, "no xdg-open");
        assert_eq!(
            guides_failure_notice(&e),
            "Could not open the user guides: no xdg-open. They are at https://github.com/ben-page/jetty/blob/main/docs/user/README.md."
        );
    }
}
