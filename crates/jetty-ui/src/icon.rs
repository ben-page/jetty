//! The window icon, for desktops that read it from the window rather than
//! from the desktop entry (X11 title bars and task switchers). Wayland
//! desktops ignore it and resolve `Icon=jetty` through the app id instead.

use std::sync::{Arc, OnceLock};

/// The 128 px export of `assets/icons/jetty.svg` (`scripts/export-icons.sh`).
const PNG: &[u8] = include_bytes!("../../../assets/icons/hicolor/128x128/apps/jetty.png");

/// The decoded window icon, or `None` (logged) if the embedded PNG cannot be
/// decoded; the window then opens without one.
pub(crate) fn window_icon() -> Option<Arc<egui::IconData>> {
    decoded()
}

/// The icon as an image for a texture (About), or `None` if it did not decode.
pub(crate) fn icon_image() -> Option<egui::ColorImage> {
    let icon = decoded()?;
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [icon.width as usize, icon.height as usize],
        &icon.rgba,
    ))
}

/// The embedded PNG, decoded once and shared.
fn decoded() -> Option<Arc<egui::IconData>> {
    static ICON: OnceLock<Option<Arc<egui::IconData>>> = OnceLock::new();
    ICON.get_or_init(|| match eframe::icon_data::from_png_bytes(PNG) {
        Ok(icon) => Some(Arc::new(icon)),
        Err(e) => {
            tracing::warn!(error = %e, "the embedded window icon did not decode; opening without one");
            None
        }
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icon_decodes_to_a_square_rgba_image() {
        let icon = window_icon().expect("the embedded PNG decodes");
        assert_eq!((icon.width, icon.height), (128, 128));
        assert_eq!(icon.rgba.len(), 128 * 128 * 4);
        let centre = ((64 * 128 + 64) * 4) as usize;
        assert_eq!(
            icon.rgba[centre + 3],
            255,
            "the tile is opaque at its centre"
        );
    }

    #[test]
    fn icon_image_is_the_128_px_tile() {
        let image = icon_image().expect("the embedded PNG decodes");
        assert_eq!([image.width(), image.height()], [128, 128]);
    }
}
