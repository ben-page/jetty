//! What the settings dialog says besides its settings: the error banner above
//! the pages, and the "Discard changes?" question that replaces them.

use egui::{Color32, RichText, Ui};

use super::draw::TITLE_PT;
use crate::chrome::ChromeColors;

/// Error text on a dark chrome.
const ERROR_ON_DARK: Color32 = Color32::from_rgb(0xf0, 0x6b, 0x6b);
/// Error text on a light chrome: darker, so it reads.
const ERROR_ON_LIGHT: Color32 = Color32::from_rgb(0xb0, 0x1e, 0x1e);
/// The space under the notices, in points.
const GAP: f32 = 8.0;
/// Most config errors the banner lists; the rest are counted in one line, so
/// a broken table does not push the pages out of view.
const MAX_BANNER_ERRORS: usize = 10;

/// The error banner (every error in the config file at the last load) and
/// the last Save's error, each a line of framing over its text, above the
/// pages. Draws nothing when there are none.
pub(super) fn notices(
    ui: &mut Ui,
    reload_errors: &[String],
    save_error: Option<&str>,
    chrome: &ChromeColors,
) {
    let color = if chrome.dark {
        ERROR_ON_DARK
    } else {
        ERROR_ON_LIGHT
    };
    if !reload_errors.is_empty() {
        let frame = match reload_errors.len() {
            1 => "config.toml has an error; a change elsewhere in the file still saves, a change to a table or setting listed here is refused:".to_owned(),
            n => format!("config.toml has {n} errors; a change elsewhere in the file still saves, a change to a table or setting listed here is refused:"),
        };
        ui.label(RichText::new(frame).color(color));
        for text in reload_errors.iter().take(MAX_BANNER_ERRORS) {
            ui.label(RichText::new(text).color(color));
        }
        if let Some(more) = reload_errors.len().checked_sub(MAX_BANNER_ERRORS)
            && more > 0
        {
            ui.label(RichText::new(format!("and {more} more")).color(color));
        }
        ui.add_space(GAP);
    }
    // Every refused Save says why, even with the same text as a banner line:
    // the banner says the rest of the file still saves, so it does not explain a refusal.
    if let Some(text) = save_error {
        notice(ui, "Not saved:", text, color);
    }
}

/// A line saying what the error is, over the error.
fn notice(ui: &mut Ui, frame: &str, error: &str, color: Color32) {
    ui.label(RichText::new(frame).color(color));
    ui.label(RichText::new(error).color(color));
    ui.add_space(GAP);
}

/// The question that replaces the pages once Cancel finds edits.
pub(super) fn discard_question(ui: &mut Ui, chrome: &ChromeColors) {
    ui.add_space(GAP);
    ui.label(
        RichText::new("Discard changes?")
            .size(TITLE_PT)
            .color(chrome.strong),
    );
    ui.add_space(4.0);
    ui.label(RichText::new("Your edits to the settings will be lost.").color(chrome.dim));
}
